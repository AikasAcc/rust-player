//! Stand-in for the Windows-only WASAPI Exclusive backend.
//!
//! Other systems only have the shared output. Every entry point reports that
//! Exclusive output is unavailable, so `audio::play` falls back as it does
//! when a Windows device refuses Exclusive access.
use rtrb::Consumer;
use std::sync::Arc;

use super::{Backend, OutputFormat, OutputOptions, RenderState, decoder::SourceFormat};

const UNAVAILABLE: &str = "Exclusive output is only available on Windows";

pub struct Exclusive {
    output: OutputFormat,
}

impl Exclusive {
    pub fn prepare(
        _device: Option<&str>,
        _source: &SourceFormat,
        _options: OutputOptions,
        _state: Arc<RenderState>,
    ) -> Result<Self, String> {
        Err(UNAVAILABLE.into())
    }
}

impl Backend for Exclusive {
    type Stream = ();

    fn format(&self) -> &OutputFormat {
        &self.output
    }

    fn start(
        self,
        _: Consumer<u32>,
        _: Arc<RenderState>,
    ) -> Result<(Self::Stream, Option<u32>), String> {
        Err(UNAVAILABLE.into())
    }
}

pub(super) fn exclusive_formats(
    _preferred: Option<&str>,
    _rate: u32,
) -> Result<Vec<(u32, Vec<u16>)>, String> {
    Err(UNAVAILABLE.into())
}
