//! Where a kernel keeps things, read from its own description of itself (BTF).
//!
//! The tracker's programs read a few fields of the kernel's requests, which lie at other places in other kernels. Each
//! kernel since 5.4 can carry a description of all its types, and that of every distribution supported here does.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

const INT: u32 = 1;
const POINTER: u32 = 2;
const STRUCT: u32 = 4;
const ENUM: u32 = 6;
const TYPEDEF: u32 = 8;
const VOLATILE: u32 = 9;
const RESTRICT: u32 = 11;
const FUNCTION: u32 = 13;
const TYPE_TAG: u32 = 18;

pub struct Btf {
    bytes: Vec<u8>,
    /// Where the names start.
    names: usize,
    /// Where each type starts, by its number. Number nought is `void`, which is not there.
    types: Vec<usize>,
}

impl Btf {
    pub fn of_this_kernel() -> Result<Self> {
        let path = Path::new("/sys/kernel/btf/vmlinux");
        let bytes = fs::read(path).with_context(|| {
            format!("{}: this kernel does not describe itself, so writes cannot be tracked", path.display())
        })?;
        Self::parse(bytes)
    }

    fn parse(bytes: Vec<u8>) -> Result<Self> {
        ensure!(bytes.starts_with(&[0x9f, 0xeb, 1]), "the kernel describes itself in a way this agent does not know");
        let mut btf = Self { bytes, names: 0, types: vec![0] };
        let head = btf.number(4)? as usize;
        let mut at = head + btf.number(8)? as usize;
        let end = at + btf.number(12)? as usize;
        btf.names = head + btf.number(16)? as usize;
        while at < end {
            btf.types.push(at);
            let (kind, count) = btf.kind(at)?;
            at += 12
                + match kind {
                    INT | 14 | 17 => 4,
                    POINTER | 7..=12 | 16 | TYPE_TAG => 0,
                    3 => 12,
                    STRUCT | 5 | 15 | 19 => 12 * count,
                    ENUM | FUNCTION => 8 * count,
                    other => bail!("the kernel describes itself with a kind of type this agent does not know: {other}"),
                };
        }
        Ok(btf)
    }

    /// How far into the struct `of` its field `name` lies, which has to be `size` bytes long.
    pub fn place(&self, of: &str, name: &str, size: u32) -> Result<u32> {
        let (place, is) = self.find(of, name)?;
        ensure!(is == size, "this kernel's {of}.{name} is not {size} bytes but {is}");
        Ok(place)
    }

    /// As `place`, for a field that is a struct itself, of any size.
    pub fn start(&self, of: &str, name: &str) -> Result<u32> {
        Ok(self.find(of, name)?.0)
    }

    /// Where a field is, and how long.
    fn find(&self, of: &str, name: &str) -> Result<(u32, u32)> {
        for &at in &self.types[1..] {
            let (kind, count) = self.kind(at)?;
            if kind != STRUCT || !self.is_called(at, of)? {
                continue;
            }
            for field in (0..count).map(|field| at + 12 + 12 * field) {
                if !self.is_called(field, name)? {
                    continue;
                }
                // With fields of a few bits in the struct, their length is in the same number.
                let bits = match self.number(at + 4)? >> 31 {
                    0 => self.number(field + 8)?,
                    _ => self.number(field + 8)? & 0xff_ffff,
                };
                ensure!(bits % 8 == 0, "this kernel's {of}.{name} is a few bits only");
                return Ok((bits / 8, self.size(self.number(field + 4)?)?));
            }
        }
        bail!("this kernel has no {of}.{name}")
    }

    /// Makes sure that the tracepoint `event` hands over `count` things, and a pointer to the struct `first` first.
    pub fn expect_event(&self, event: &str, count: usize, first: &str) -> Result<()> {
        let called = format!("btf_trace_{event}");
        for &at in &self.types[1..] {
            if self.kind(at)?.0 != TYPEDEF || !self.is_called(at, &called)? {
                continue;
            }
            let function = self.points_to(self.number(at + 8)?)?;
            let (kind, arguments) = self.kind(function)?;
            // The kernel hands over something of its own before them.
            ensure!(kind == FUNCTION && arguments == count + 1, "this kernel's {event} is another than expected");
            let first_is = self.points_to(self.number(function + 12 + 8 + 4)?)?;
            ensure!(
                self.kind(first_is)?.0 == STRUCT && self.is_called(first_is, first)?,
                "this kernel's {event} does not start with a {first}"
            );
            return Ok(());
        }
        bail!("this kernel has no {event}")
    }

    fn number(&self, at: usize) -> Result<u32> {
        let four = self.bytes.get(at..at + 4).context("the kernel's description of itself ends early")?;
        Ok(u32::from_le_bytes(four.try_into()?))
    }

    /// What kind of type starts there, and how many parts it has.
    fn kind(&self, at: usize) -> Result<(u32, usize)> {
        let info = self.number(at + 4)?;
        Ok((info >> 24 & 0x1f, (info & 0xffff) as usize))
    }

    fn is_called(&self, at: usize, name: &str) -> Result<bool> {
        let at = self.names + self.number(at)? as usize;
        let bytes = self.bytes.get(at..).unwrap_or_default();
        Ok(bytes.strip_prefix(name.as_bytes()).is_some_and(|rest| rest.first() == Some(&0)))
    }

    /// Follows other names for a type to the type itself.
    fn plain(&self, mut number: u32) -> Result<usize> {
        loop {
            let at = *self.types.get(number as usize).context("a type that is not there")?;
            ensure!(at != 0, "a type that is nothing");
            match self.kind(at)?.0 {
                TYPEDEF | VOLATILE..=RESTRICT | TYPE_TAG => number = self.number(at + 8)?,
                _ => return Ok(at),
            }
        }
    }

    fn points_to(&self, number: u32) -> Result<usize> {
        let at = self.plain(number)?;
        ensure!(self.kind(at)?.0 == POINTER, "a type that should be a pointer is not");
        self.plain(self.number(at + 8)?)
    }

    fn size(&self, number: u32) -> Result<u32> {
        let at = self.plain(number)?;
        match self.kind(at)?.0 {
            POINTER => Ok(8),
            _ => self.number(at + 8),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Puts a small description together, as the kernel would.
    fn small(bit_fields: bool) -> Vec<u8> {
        let names = b"\0sector_t\0request\0at\0flags\0btf_trace_done\0";
        let name = |of: &str| {
            let of = [&[0], of.as_bytes(), &[0]].concat();
            names.windows(of.len()).position(|some| some == of).unwrap() as u32 + 1
        };
        let bits = |at: u32| if bit_fields { 3 << 24 | at } else { at };
        #[rustfmt::skip]
        let types: Vec<u32> = [
            vec![0, INT << 24, 8, 64], // 1
            vec![0, INT << 24, 4, 32], // 2
            vec![name("sector_t"), TYPEDEF << 24, 1], // 3
            vec![name("request"), u32::from(bit_fields) << 31 | STRUCT << 24 | 2, 24,
                 name("flags"), 2, bits(32), name("at"), 3, bits(128)], // 4
            vec![0, POINTER << 24, 4], // 5
            vec![0, POINTER << 24, 0], // 6
            vec![0, FUNCTION << 24 | 3, 0, 0, 6, 0, 5, 0, 2], // 7
            vec![0, POINTER << 24, 7], // 8
            vec![name("btf_trace_done"), TYPEDEF << 24, 8], // 9
        ]
        .concat();
        let length = types.len() as u32 * 4;
        let head = [0x1_eb9f, 24, 0, length, length, names.len() as u32];
        let mut bytes: Vec<u8> = head.iter().chain(&types).flat_map(|number| number.to_le_bytes()).collect();
        bytes.extend_from_slice(names);
        bytes
    }

    #[test]
    fn fields_and_events_are_found() {
        for bit_fields in [false, true] {
            let btf = Btf::parse(small(bit_fields)).unwrap();
            assert_eq!(btf.place("request", "at", 8).unwrap(), 16);
            assert_eq!(btf.place("request", "flags", 4).unwrap(), 4);
            assert_eq!(btf.start("request", "at").unwrap(), 16);
            assert!(btf.place("request", "at", 4).is_err());
            assert!(btf.place("request", "fla", 4).is_err());
            assert!(btf.place("sector_t", "at", 8).is_err());
            btf.expect_event("done", 2, "request").unwrap();
            assert!(btf.expect_event("done", 1, "request").is_err());
            assert!(btf.expect_event("done", 2, "at").is_err());
            assert!(btf.expect_event("begun", 2, "request").is_err());
        }
    }

    #[test]
    fn a_description_that_ends_early_is_refused() {
        let whole = small(false);
        for length in [0, 3, 20, 60, 100] {
            assert!(Btf::parse(whole[..length].to_vec()).is_err(), "{length}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_kernel_is_understood() {
        // Such a server is refused before it is copied.
        if !std::path::Path::new("/sys/kernel/btf/vmlinux").exists() {
            return eprintln!("this kernel says nothing of its types, so there is nothing to test here");
        }
        let btf = Btf::of_this_kernel().unwrap();
        assert!(btf.place("request", "__sector", 8).unwrap() > 0);
        btf.expect_event("block_rq_complete", 3, "request").unwrap();
    }
}
