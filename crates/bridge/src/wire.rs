//! What the two sides say to each other: frames of a `u32` length, a byte that says what it is, and its fields, all
//! little-endian.

use std::io::{self, Read, Write};

/// The most a frame may hold: a sampler's state can be large.
const MOST: usize = 1 << 30;

/// What a frame asks for ([`crate::server`] answers each but [`SET_PARAM`], [`OFFLINE`] with one frame of the same kind).
pub const HELLO: u8 = 1;
pub const SCAN: u8 = 2;
pub const CREATE: u8 = 3;
pub const ACTIVATE: u8 = 4;
pub const PROCESS: u8 = 5;
pub const SAVE: u8 = 6;
pub const LOAD: u8 = 7;
pub const TEXT: u8 = 8;
pub const SET_PARAM: u8 = 9;
pub const OFFLINE: u8 = 10;
pub const PRESETS: u8 = 11;
pub const PRESET: u8 = 12;
pub const VALUES: u8 = 13;

/// The kinds of an event in a [`PROCESS`] frame: an offset, a key, voice or param, then values.
pub const NOTE_START: u8 = 1;
pub const NOTE_OFF: u8 = 2;
pub const CHOKE: u8 = 3;
pub const TUNE: u8 = 4;
pub const PARAM: u8 = 5;
pub const MIDI: u8 = 6;
pub const RESET: u8 = 7;

/// A frame being written.
#[derive(Default)]
pub struct Out(pub Vec<u8>);

impl Out {
    pub fn new(kind: u8) -> Self {
        let mut out = Self(vec![0; 4]);
        out.u8(kind);
        out
    }

    /// Starts over with `kind`, the memory kept.
    pub fn restart(&mut self, kind: u8) {
        self.0.clear();
        self.0.extend([0; 4]);
        self.u8(kind);
    }

    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    pub fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }

    pub fn f32(&mut self, v: f32) {
        self.0.extend(v.to_le_bytes());
    }

    pub fn f64(&mut self, v: f64) {
        self.0.extend(v.to_le_bytes());
    }

    pub fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        self.0.extend(v);
    }

    pub fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }

    pub fn samples(&mut self, v: &[f32]) {
        self.0.extend(v.iter().flat_map(|s| s.to_le_bytes()));
    }

    pub fn send(&mut self, to: &mut impl Write) -> io::Result<()> {
        let len = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&len.to_le_bytes());
        to.write_all(&self.0)
    }
}

/// A frame as read: every field past its end is 0 or empty.
#[derive(Default)]
pub struct In {
    data: Vec<u8>,
    at: usize,
}

impl In {
    /// Waits for the next frame, over this one: what it is.
    pub fn read(&mut self, from: &mut impl Read) -> io::Result<u8> {
        let mut len = [0; 4];
        from.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if !(1..=MOST).contains(&len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.data.resize(len, 0);
        from.read_exact(&mut self.data)?;
        self.at = 1;
        Ok(self.data[0])
    }

    /// Takes the first frame off `inbox`, where it holds a whole one, over this one.
    pub fn take_from(&mut self, inbox: &mut Vec<u8>) -> bool {
        let Some(len) = inbox.first_chunk::<4>() else {
            return false;
        };
        let end = 4 + (u32::from_le_bytes(*len) as usize).clamp(1, MOST);
        if inbox.len() < end {
            return false;
        }
        self.data.clear();
        self.data.extend(&inbox[4..end]);
        self.at = 1;
        inbox.drain(..end);
        true
    }

    fn take<const N: usize>(&mut self) -> [u8; N] {
        let bytes = self.data.get(self.at..self.at + N);
        self.at += N;
        bytes.map_or([0; N], |b| b.try_into().expect("as many"))
    }

    pub fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }

    pub fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }

    pub fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }

    pub fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.take())
    }

    pub fn f64(&mut self) -> f64 {
        f64::from_le_bytes(self.take())
    }

    pub fn bytes(&mut self) -> &[u8] {
        let len = self.u32() as usize;
        let from = self.at.min(self.data.len());
        let to = from.saturating_add(len).min(self.data.len());
        self.at = to;
        &self.data[from..to]
    }

    pub fn str(&mut self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }

    pub fn samples(&mut self, into: &mut [f32]) {
        for s in into {
            *s = self.f32();
        }
    }
}
