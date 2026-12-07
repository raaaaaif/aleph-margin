//! Minimal zero-dependency Rust client for Elodin `v0.22.0` Impeller2 binary TCP framing.
//!
//! Speaks the exact wire format implemented in `elodin/libs/impeller`:
//!   `[len: u32 LE][packet_ty: u8][id: [u8; 2]][req_id: u8][payload...]`
//!
//! Supports:
//! - Sending `VTableMsg` + `VTableStream` subscriptions for arbitrary components (`imu.gyro`,
//!   `imu.capture_us`, `imu.seq`) directly to unmodified `elodin-db v0.22.0`.
//! - Both `stock-fifo` (reproducing upstream `fsw/mekf/src/main.rs` sequential `sub.next()`
//!   TCP `SO_RCVBUF` drain) and `drain-latest` (draining queued socket packets non-blockingly
//!   so only the freshest hardware-timestamped sample drives downstream control).
//! - Publishing live `margin.*` telemetry tables (`margin.aoi_ms`, `margin.sr_wealth`,
//!   `margin.root_cause`) back into `elodin-db` for real-time Elodin Editor inspection.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const FNV32_OFFSET: u32 = 0x811c_9dc5;
const FNV32_PRIME: u32 = 0x0100_0193;
const FNV64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV64_PRIME: u64 = 0x0100_0000_01b3;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketTy {
    Msg = 0,
    Table = 1,
}

type RawPacket = (u8, [u8; 2], Vec<u8>);

#[repr(u8)]
#[derive(Debug, Clone, Copy)]
pub enum PrimType {
    U64 = 3,
    F32 = 9,
}

/// Impeller2 `ComponentId::new(name)` (FNV-1a 64-bit masked to positive i64).
pub const fn component_id(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let mut h = FNV64_OFFSET;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(FNV64_PRIME);
        i += 1;
    }
    h & !(1u64 << 63)
}

/// Impeller2 `Msg::ID` = `fnv1a_hash_str_16_xor(schema_name).to_le_bytes()`.
pub const fn msg_packet_id(schema_name: &str) -> [u8; 2] {
    let bytes = schema_name.as_bytes();
    let mut h = FNV32_OFFSET;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(FNV32_PRIME);
        i += 1;
    }
    let folded = ((h >> 16) ^ (h & 0xffff)) as u16;
    folded.to_le_bytes()
}

pub const VTABLE_MSG_ID: [u8; 2] = msg_packet_id("VTableMsg");
pub const VTABLE_STREAM_ID: [u8; 2] = msg_packet_id("VTableStream");
pub const SET_COMP_META_ID: [u8; 2] = msg_packet_id("SetComponentMetadata");

fn push_varint_u64(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
            buf.push(byte);
        } else {
            buf.push(byte);
            break;
        }
    }
}

fn push_varint_usize(buf: &mut Vec<u8>, v: usize) {
    push_varint_u64(buf, v as u64);
}

#[derive(Clone)]
enum WireOp {
    Data { offset: u16, len: u16 },
    Table { offset: u16, len: u16 },
    Component { component_id_ref: u16 },
    Schema { ty_ref: u16, dim_ref: u16, arg_ref: u16 },
    Timestamp { source_ref: u16, arg_ref: u16 },
}

struct WireField {
    offset: u16,
    len: u16,
    arg_ref: u16,
}

struct VTableBuilder {
    ops: Vec<WireOp>,
    fields: Vec<WireField>,
    data: Vec<u8>,
}

impl VTableBuilder {
    fn new() -> Self {
        Self {
            ops: Vec::new(),
            fields: Vec::new(),
            data: Vec::new(),
        }
    }

    fn push_data(&mut self, bytes: &[u8]) -> u16 {
        // Align every data entry to 8 bytes so zerocopy `<[u64]>::try_ref_from_bytes`
        // inside `elodin-db` VTable::realize always satisfies alignment invariants.
        while !self.data.len().is_multiple_of(8) {
            self.data.push(0);
        }
        let offset = self.data.len() as u16;
        self.data.extend_from_slice(bytes);
        let idx = self.ops.len() as u16;
        self.ops.push(WireOp::Data {
            offset,
            len: bytes.len() as u16,
        });
        idx
    }

    fn push_table_slice(&mut self, offset: u16, len: u16) -> u16 {
        let idx = self.ops.len() as u16;
        self.ops.push(WireOp::Table { offset, len });
        idx
    }

    fn push_component(&mut self, name: &str) -> u16 {
        let cid = component_id(name).to_le_bytes();
        let data_ref = self.push_data(&cid);
        let idx = self.ops.len() as u16;
        self.ops.push(WireOp::Component {
            component_id_ref: data_ref,
        });
        idx
    }

    fn push_timestamp(&mut self, ts_table_ref: u16, inner_ref: u16) -> u16 {
        let idx = self.ops.len() as u16;
        self.ops.push(WireOp::Timestamp {
            source_ref: ts_table_ref,
            arg_ref: inner_ref,
        });
        idx
    }

    fn push_schema(&mut self, prim: PrimType, dims: &[u64], inner_ref: u16) -> u16 {
        // Impeller2 `PrimType` is `#[repr(u64)]` on the wire (8-byte little-endian).
        let ty_ref = self.push_data(&(prim as u64).to_le_bytes());
        let mut dim_bytes = Vec::with_capacity(dims.len() * 8);
        for d in dims {
            dim_bytes.extend_from_slice(&d.to_le_bytes());
        }
        let dim_ref = self.push_data(&dim_bytes);
        let idx = self.ops.len() as u16;
        self.ops.push(WireOp::Schema {
            ty_ref,
            dim_ref,
            arg_ref: inner_ref,
        });
        idx
    }

    fn add_field(&mut self, offset: u16, len: u16, arg_ref: u16) {
        self.fields.push(WireField {
            offset,
            len,
            arg_ref,
        });
    }

    /// Encode `VTableMsg { id, vtable }` in exact Postcard binary format.
    fn encode_vtable_msg(&self, id: [u8; 2]) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        // VTableMsg.id: [u8; 2]
        out.extend_from_slice(&id);
        // VTable.ops: Vec<Op>
        push_varint_usize(&mut out, self.ops.len());
        for op in &self.ops {
            match *op {
                WireOp::Data { offset, len } => {
                    out.push(0); // Op::Data
                    push_varint_u64(&mut out, offset as u64);
                    push_varint_u64(&mut out, len as u64);
                }
                WireOp::Table { offset, len } => {
                    out.push(1); // Op::Table
                    push_varint_u64(&mut out, offset as u64);
                    push_varint_u64(&mut out, len as u64);
                }
                WireOp::Component { component_id_ref } => {
                    out.push(3); // Op::Component
                    push_varint_u64(&mut out, component_id_ref as u64);
                }
                WireOp::Schema {
                    ty_ref,
                    dim_ref,
                    arg_ref,
                } => {
                    out.push(4); // Op::Schema
                    push_varint_u64(&mut out, ty_ref as u64);
                    push_varint_u64(&mut out, dim_ref as u64);
                    push_varint_u64(&mut out, arg_ref as u64);
                }
                WireOp::Timestamp {
                    source_ref,
                    arg_ref,
                } => {
                    out.push(5); // Op::Timestamp
                    push_varint_u64(&mut out, source_ref as u64);
                    push_varint_u64(&mut out, arg_ref as u64);
                }
            }
        }
        // VTable.fields: Vec<Field>
        push_varint_usize(&mut out, self.fields.len());
        for f in &self.fields {
            push_varint_u64(&mut out, f.offset as u64);
            push_varint_u64(&mut out, f.len as u64);
            push_varint_u64(&mut out, f.arg_ref as u64);
        }
        // VTable.data: Vec<u8>
        push_varint_usize(&mut out, self.data.len());
        out.extend_from_slice(&self.data);
        out
    }
}

/// Decoded live IMU row received from `elodin-db v0.22.0`.
#[derive(Debug, Clone, Copy)]
pub struct ImuPacket {
    pub gyro_rad_s: [f32; 3],
    pub capture_us: u64,
    pub seq: u64,
}

/// Fixed 32-byte naturally aligned subscriber table layout (`#[repr(C)]` padded):
/// `[gyro: [f32; 3] (0..12) | pad (12..16) | capture_us: u64 (16..24) | seq: u64 (24..32)]`.
const SUB_TABLE_ID: [u8; 2] = [0x4d, 0x01];
const SUB_TABLE_LEN: usize = 32;

/// Fixed 24-byte publisher table layout: `[time: i64 (0..8) | aoi_ms: f32 (8..12) | sr_wealth: f32 (12..16) | plant_score: f32 (16..20) | root_cause: u32 (20..24)]`.
const PUB_TABLE_ID: [u8; 2] = [0x4d, 0x02];

pub struct ImpellerClient {
    stream: TcpStream,
    read_buf: Vec<u8>,
}

impl ImpellerClient {
    pub fn connect(addr: SocketAddr, timeout: Duration) -> io::Result<Self> {
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        Ok(Self {
            stream,
            read_buf: Vec::with_capacity(4096),
        })
    }

    fn send_packet(&mut self, ty: PacketTy, id: [u8; 2], req_id: u8, body: &[u8]) -> io::Result<()> {
        let total_len = (4 + body.len()) as u32;
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&total_len.to_le_bytes());
        frame.push(ty as u8);
        frame.extend_from_slice(&id);
        frame.push(req_id);
        frame.extend_from_slice(body);
        self.stream.write_all(&frame)
    }

    /// Subscribe to live `imu.gyro`, `imu.capture_us`, and `imu.seq` tables from `elodin-db`.
    pub fn subscribe_imu(&mut self) -> io::Result<()> {
        let mut b = VTableBuilder::new();
        let c_gyro = b.push_component("imu.gyro");
        let s_gyro = b.push_schema(PrimType::F32, &[3], c_gyro);
        b.add_field(0, 12, s_gyro);

        let c_cap = b.push_component("imu.capture_us");
        let s_cap = b.push_schema(PrimType::U64, &[1], c_cap);
        b.add_field(16, 8, s_cap);

        let c_seq = b.push_component("imu.seq");
        let s_seq = b.push_schema(PrimType::U64, &[1], c_seq);
        b.add_field(24, 8, s_seq);

        let vtable_bytes = b.encode_vtable_msg(SUB_TABLE_ID);
        self.send_packet(PacketTy::Msg, VTABLE_MSG_ID, 0, &vtable_bytes)?;
        // VTableStream { id: SUB_TABLE_ID } serializes directly as 2 bytes in Postcard
        self.send_packet(PacketTy::Msg, VTABLE_STREAM_ID, 1, &SUB_TABLE_ID)?;
        Ok(())
    }

    /// Register human-readable component metadata name in `elodin-db`.
    fn register_component_metadata(&mut self, name: &str) -> io::Result<()> {
        let mut body = Vec::with_capacity(32 + name.len());
        push_varint_u64(&mut body, component_id(name));
        push_varint_usize(&mut body, name.len());
        body.extend_from_slice(name.as_bytes());
        body.push(0); // empty metadata HashMap
        self.send_packet(PacketTy::Msg, SET_COMP_META_ID, 0, &body)
    }

    /// Register output `margin.*` VTable so live detector telemetry streams into `elodin-db` & Editor.
    pub fn register_margin_output(&mut self) -> io::Result<()> {
        for name in [
            "margin.aoi_ms",
            "margin.sr_wealth",
            "margin.plant_score",
            "margin.root_cause",
        ] {
            self.register_component_metadata(name)?;
        }

        let mut b = VTableBuilder::new();
        let ts_ref = b.push_table_slice(0, 8);

        let c_aoi = b.push_component("margin.aoi_ms");
        let s_aoi = b.push_schema(PrimType::F32, &[], c_aoi);
        let t_aoi = b.push_timestamp(ts_ref, s_aoi);
        b.add_field(8, 4, t_aoi);

        let c_sr = b.push_component("margin.sr_wealth");
        let s_sr = b.push_schema(PrimType::F32, &[], c_sr);
        let t_sr = b.push_timestamp(ts_ref, s_sr);
        b.add_field(12, 4, t_sr);

        let c_pl = b.push_component("margin.plant_score");
        let s_pl = b.push_schema(PrimType::F32, &[], c_pl);
        let t_pl = b.push_timestamp(ts_ref, s_pl);
        b.add_field(16, 4, t_pl);

        let c_rc = b.push_component("margin.root_cause");
        let s_rc = b.push_schema(PrimType::F32, &[], c_rc);
        let t_rc = b.push_timestamp(ts_ref, s_rc);
        b.add_field(20, 4, t_rc);

        let vtable_bytes = b.encode_vtable_msg(PUB_TABLE_ID);
        self.send_packet(PacketTy::Msg, VTABLE_MSG_ID, 0, &vtable_bytes)
    }

    pub fn publish_margin(
        &mut self,
        time_us: i64,
        aoi_ms: f32,
        sr_wealth: f32,
        plant_score: f32,
        root_cause_code: u8,
    ) -> io::Result<()> {
        let mut body = [0u8; 24];
        body[0..8].copy_from_slice(&time_us.to_le_bytes());
        body[8..12].copy_from_slice(&aoi_ms.to_le_bytes());
        body[12..16].copy_from_slice(&sr_wealth.to_le_bytes());
        body[16..20].copy_from_slice(&plant_score.to_le_bytes());
        body[20..24].copy_from_slice(&(root_cause_code as f32).to_le_bytes());
        self.send_packet(PacketTy::Table, PUB_TABLE_ID, 0, &body)
    }

    fn read_one_packet(&mut self) -> io::Result<Option<RawPacket>> {
        let mut len_bytes = [0u8; 4];
        match self.stream.read_exact(&mut len_bytes) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
        let total_len = u32::from_le_bytes(len_bytes) as usize;
        if !(4..=1_048_576).contains(&total_len) {
            return Err(io::Error::new(ErrorKind::InvalidData, "invalid Impeller packet length"));
        }
        self.read_buf.resize(total_len, 0);
        self.stream.read_exact(&mut self.read_buf)?;
        let ty = self.read_buf[0];
        let id = [self.read_buf[1], self.read_buf[2]];
        let body = self.read_buf[4..].to_vec();
        Ok(Some((ty, id, body)))
    }

    fn decode_imu_table(body: &[u8]) -> Option<ImuPacket> {
        if body.len() < SUB_TABLE_LEN {
            return None;
        }
        let gx = f32::from_le_bytes(body[0..4].try_into().ok()?);
        let gy = f32::from_le_bytes(body[4..8].try_into().ok()?);
        let gz = f32::from_le_bytes(body[8..12].try_into().ok()?);
        let capture_us = u64::from_le_bytes(body[16..24].try_into().ok()?);
        let seq = u64::from_le_bytes(body[24..32].try_into().ok()?);
        Some(ImuPacket {
            gyro_rad_s: [gx, gy, gz],
            capture_us,
            seq,
        })
    }

    /// Read next IMU table packet. When `drain_latest` is true, immediately drains any
    /// already-buffered stale frames from the Linux/macOS TCP `SO_RCVBUF` without blocking,
    /// returning `(latest_packet, skipped_stale_count)` — implementing our upstream RFC fix.
    pub fn next_imu(&mut self, drain_latest: bool) -> io::Result<Option<(ImuPacket, u32)>> {
        self.stream.set_nonblocking(false)?;
        self.stream.set_read_timeout(Some(Duration::from_millis(500)))?;

        let mut latest: Option<ImuPacket> = None;
        // Wait for at least one matching Table packet
        for _ in 0..32 {
            let Some((ty, id, body)) = self.read_one_packet()? else {
                return Ok(None);
            };
            if ty == PacketTy::Table as u8
                && id == SUB_TABLE_ID
                && let Some(pkt) = Self::decode_imu_table(&body)
            {
                latest = Some(pkt);
                break;
            }
        }
        let Some(mut cur) = latest else {
            return Ok(None);
        };

        let mut skipped = 0u32;
        if drain_latest {
            // Drain all already-queued frames sitting in kernel TCP SO_RCVBUF non-blockingly
            self.stream.set_nonblocking(true)?;
            loop {
                let mut len_bytes = [0u8; 4];
                match self.stream.read(&mut len_bytes) {
                    Ok(0) => break,
                    Ok(n) if n < 4 => {
                        // Finish reading partial header in blocking mode so framing never desyncs
                        self.stream.set_nonblocking(false)?;
                        self.stream.read_exact(&mut len_bytes[n..4])?;
                        let total_len = u32::from_le_bytes(len_bytes) as usize;
                        if !(4..=1_048_576).contains(&total_len) {
                            break;
                        }
                        self.read_buf.resize(total_len, 0);
                        self.stream.read_exact(&mut self.read_buf)?;
                        if self.read_buf[0] == PacketTy::Table as u8
                            && [self.read_buf[1], self.read_buf[2]] == SUB_TABLE_ID
                            && let Some(pkt) = Self::decode_imu_table(&self.read_buf[4..])
                        {
                            cur = pkt;
                            skipped += 1;
                        }
                        self.stream.set_nonblocking(true)?;
                    }
                    Ok(_) => {
                        let total_len = u32::from_le_bytes(len_bytes) as usize;
                        if !(4..=1_048_576).contains(&total_len) {
                            break;
                        }
                        self.stream.set_nonblocking(false)?;
                        self.read_buf.resize(total_len, 0);
                        self.stream.read_exact(&mut self.read_buf)?;
                        if self.read_buf[0] == PacketTy::Table as u8
                            && [self.read_buf[1], self.read_buf[2]] == SUB_TABLE_ID
                            && let Some(pkt) = Self::decode_imu_table(&self.read_buf[4..])
                        {
                            cur = pkt;
                            skipped += 1;
                        }
                        self.stream.set_nonblocking(true)?;
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        let _ = self.stream.set_nonblocking(false);
                        return Err(e);
                    }
                }
            }
            let _ = self.stream.set_nonblocking(false);
        }

        Ok(Some((cur, skipped)))
    }
}
