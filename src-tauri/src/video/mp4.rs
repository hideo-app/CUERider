//! Just enough of the MP4 / QuickTime box structure to read the video track's edit list.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// box payloads read whole (moov is small; the media data is never read)
const MAX_MOOV: u64 = 64 << 20;

struct Boxes<'a> {
  data: &'a [u8],
}

impl<'a> Iterator for Boxes<'a> {
  type Item = ([u8; 4], &'a [u8]);
  fn next(&mut self) -> Option<Self::Item> {
    if self.data.len() < 8 {
      return None;
    }
    let size = u32::from_be_bytes(self.data[0..4].try_into().ok()?) as u64;
    let kind: [u8; 4] = self.data[4..8].try_into().ok()?;
    let (head, size) = match size {
      1 => (16, u64::from_be_bytes(self.data.get(8..16)?.try_into().ok()?)),
      0 => (8, self.data.len() as u64),
      s => (8, s),
    };
    let size = (size as usize).min(self.data.len());
    if size < head {
      return None;
    }
    let body = &self.data[head..size];
    self.data = &self.data[size..];
    Some((kind, body))
  }
}

fn boxes(data: &[u8]) -> Boxes<'_> {
  Boxes { data }
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
  boxes(data).find(|(k, _)| k == kind).map(|(_, b)| b)
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
  Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn be64(d: &[u8], at: usize) -> Option<u64> {
  Some(u64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

/// timescale of an mvhd / mdhd payload
fn timescale(d: &[u8]) -> Option<u32> {
  let at = if d.first() == Some(&1) { 20 } else { 12 };
  be32(d, at).filter(|t| *t > 0)
}

/// the moov box of a file, wherever it is
fn read_moov(path: &str) -> Option<Vec<u8>> {
  let mut f = File::open(path).ok()?;
  let len = f.metadata().ok()?.len();
  let mut pos = 0u64;
  while pos + 8 <= len {
    f.seek(SeekFrom::Start(pos)).ok()?;
    let mut head = [0u8; 16];
    f.read_exact(&mut head[..8]).ok()?;
    let size = u32::from_be_bytes(head[0..4].try_into().ok()?) as u64;
    let (hlen, size) = match size {
      1 => {
        f.read_exact(&mut head[8..16]).ok()?;
        (16, u64::from_be_bytes(head[8..16].try_into().ok()?))
      }
      0 => (8, len - pos),
      s => (8, s),
    };
    if size < hlen {
      return None;
    }
    if &head[4..8] == b"moov" {
      if size > MAX_MOOV {
        return None;
      }
      let mut body = vec![0u8; (size - hlen) as usize];
      f.read_exact(&mut body).ok()?;
      return Some(body);
    }
    pos += size;
  }
  None
}

/// the video track's edit, in seconds: media time skipped at the start (encoder delay)
/// minus the empty time inserted before it. None: not an MP4 / no edit list
pub fn video_edit(path: &str) -> Option<f64> {
  edit_of_moov(&read_moov(path)?)
}

fn edit_of_moov(moov: &[u8]) -> Option<f64> {
  let movie_scale = timescale(child(moov, b"mvhd")?)? as f64;
  for (kind, trak) in boxes(moov) {
    if &kind != b"trak" {
      continue;
    }
    let mdia = child(trak, b"mdia")?;
    if child(mdia, b"hdlr").and_then(|h| h.get(8..12)) != Some(b"vide".as_slice()) {
      continue;
    }
    let media_scale = timescale(child(mdia, b"mdhd")?)? as f64;
    let elst = child(child(trak, b"edts")?, b"elst")?;
    let v1 = elst.first() == Some(&1);
    let count = be32(elst, 4)? as usize;
    let entry = if v1 { 20 } else { 12 };
    let mut empty = 0.0;
    for i in 0..count {
      let at = 8 + i * entry;
      let (dur, media) = if v1 { (be64(elst, at)? as f64, be64(elst, at + 8)? as i64) } else { (be32(elst, at)? as f64, be32(elst, at + 4)? as i32 as i64) };
      if media == -1 {
        empty += dur / movie_scale;
        continue;
      }
      return Some(media as f64 / media_scale - empty);
    }
    return None;
  }
  None
}

#[cfg(test)]
mod tests {
  use super::*;

  fn fbox(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
  }

  #[test]
  fn reads_the_encoder_delay_of_the_video_track() {
    // mvhd v0: timescale 1000 · mdhd v0: timescale 12800 · elst: 2000 ms from media 1024
    let mut mvhd = vec![0u8; 100];
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    let mut mdhd = vec![0u8; 24];
    mdhd[12..16].copy_from_slice(&12800u32.to_be_bytes());
    let mut hdlr = vec![0u8; 24];
    hdlr[8..12].copy_from_slice(b"vide");
    let mut elst = vec![0u8, 0, 0, 0, 0, 0, 0, 1];
    elst.extend_from_slice(&2000u32.to_be_bytes());
    elst.extend_from_slice(&1024i32.to_be_bytes());
    elst.extend_from_slice(&[0, 1, 0, 0]);
    let mdia = [fbox(b"mdhd", &mdhd), fbox(b"hdlr", &hdlr)].concat();
    let trak = [fbox(b"edts", &fbox(b"elst", &elst)), fbox(b"mdia", &mdia)].concat();
    let moov = [fbox(b"mvhd", &mvhd), fbox(b"trak", &trak)].concat();
    assert_eq!(edit_of_moov(&moov), Some(0.08));
  }
}
