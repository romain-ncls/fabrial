//! A FLAC file written as the audio comes, for the recorder: mono, 24-bit,
//! frame by frame, so nothing piles up in memory. The header holds the
//! length, so it is written once the first frame exists and rewritten at
//! each `sync`: a file cut short (fabrial killed mid-call) still reads up
//! to its last sync.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream, StreamInfo};
use flacenc::config;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Fill, FrameBuf};

/// Samples per frame: FLAC's usual size.
const BLOCK: usize = 4096;
const BITS: usize = 24;
const FULL_SCALE: f32 = ((1 << (BITS - 1)) - 1) as f32;

pub struct FlacWriter {
    file: BufWriter<File>,
    config: Verified<config::Encoder>,
    info: StreamInfo,
    framebuf: FrameBuf,
    /// Samples waiting for a full frame.
    pending: Vec<i32>,
    frames: usize,
    sink: ByteSink,
}

impl FlacWriter {
    pub fn create(path: &Path, rate: u32) -> Result<Self> {
        let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let config = config::Encoder::default()
            .into_verified()
            .map_err(|(_, e)| anyhow!("FLAC encoder settings: {e:?}"))?;
        let info = StreamInfo::new(rate as usize, 1, BITS)
            .map_err(|e| anyhow!("FLAC stream settings: {e:?}"))?;
        Ok(Self {
            file: BufWriter::new(file),
            config,
            info,
            framebuf: FrameBuf::with_size(1, BLOCK).map_err(|e| anyhow!("{e:?}"))?,
            pending: Vec::with_capacity(BLOCK),
            frames: 0,
            sink: ByteSink::new(),
        })
    }

    /// Appends samples (full scale is ±1; beyond is clipped).
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        for &s in samples {
            self.pending
                .push((s.clamp(-1., 1.) * FULL_SCALE).round() as i32);
            if self.pending.len() == BLOCK {
                self.frame()?;
            }
        }
        Ok(())
    }

    /// Samples written so far, frames and pending.
    pub fn len(&self) -> u64 {
        (self.info.total_samples() + self.pending.len()) as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Rewrites the header with the length so far and flushes, so the file
    /// reads up to here. Pending samples wait for a full frame.
    pub fn sync(&mut self) -> Result<()> {
        if self.frames > 0 {
            self.header()?;
        }
        self.file.flush()?;
        Ok(())
    }

    /// Writes what is pending as a last, shorter frame, then the header.
    pub fn finish(mut self) -> Result<()> {
        if !self.pending.is_empty() {
            self.frame()?;
        }
        self.sync()
    }

    fn frame(&mut self) -> Result<()> {
        if self.pending.len() != self.framebuf.size() {
            self.framebuf.resize(self.pending.len());
        }
        self.framebuf
            .fill_interleaved(&self.pending)
            .map_err(|e| anyhow!("FLAC frame: {e:?}"))?;
        let frame =
            flacenc::encode_fixed_size_frame(&self.config, &self.framebuf, self.frames, &self.info)
                .map_err(|e| anyhow!("encoding a FLAC frame: {e:?}"))?;
        self.info.update_frame_info(&frame);
        if self.frames == 0 {
            // The header goes first, now that it can say something true.
            self.header()?;
        }
        self.sink.clear();
        frame
            .write(&mut self.sink)
            .map_err(|e| anyhow!("writing a FLAC frame: {e:?}"))?;
        self.file.write_all(self.sink.as_slice())?;
        self.frames += 1;
        self.pending.clear();
        Ok(())
    }

    /// "fLaC" and the stream info, at the start of the file.
    fn header(&mut self) -> Result<()> {
        let mut sink = ByteSink::new();
        Stream::with_stream_info(self.info.clone())
            .write(&mut sink)
            .map_err(|e| anyhow!("writing the FLAC header: {e:?}"))?;
        self.file.flush()?;
        let file = self.file.get_mut();
        let end = file.stream_position()?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(sink.as_slice())?;
        if end > 0 {
            file.seek(SeekFrom::Start(end))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> (u32, Vec<i32>) {
        let mut r = claxon::FlacReader::open(path).unwrap();
        let info = r.streaminfo();
        assert_eq!((info.channels, info.bits_per_sample), (1, 24));
        let samples = r.samples().map(|s| s.unwrap()).collect();
        (info.sample_rate, samples)
    }

    #[test]
    fn writes_what_it_was_given() {
        let dir = std::env::temp_dir().join(format!("fabrial-flac-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.flac");
        let n = BLOCK * 3 + 1234;
        let x: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let mut w = FlacWriter::create(&path, 48000).unwrap();
        w.write(&x[..5000]).unwrap();
        w.sync().unwrap();
        // Read back at a sync: the frames written so far.
        assert_eq!(read(&path).1.len(), BLOCK);
        w.write(&x[5000..]).unwrap();
        assert_eq!(w.len(), n as u64);
        w.finish().unwrap();
        let (rate, back) = read(&path);
        assert_eq!(rate, 48000);
        assert_eq!(back.len(), n);
        for (a, b) in x.iter().zip(&back) {
            assert_eq!((a * FULL_SCALE).round() as i32, *b);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
