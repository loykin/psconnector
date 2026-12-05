//! The GPU commands of one frame's video work, as command buffers submitted in order before the window's
//! own. Most work is recorded with wgpu; a system API that encodes its own commands (MetalFX) gets an
//! encoder of its own in between, since wgpu does not allow raw commands in an encoder it records into.

use eframe::wgpu;

pub(crate) struct Commands<'a> {
    device: &'a wgpu::Device,
    current: Option<wgpu::CommandEncoder>,
    done: Vec<wgpu::CommandBuffer>,
}

impl<'a> Commands<'a> {
    pub(crate) fn new(device: &'a wgpu::Device) -> Self {
        Self { device, current: None, done: Vec::new() }
    }

    fn encoder(&self) -> wgpu::CommandEncoder {
        self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("psconnector video") })
    }

    /// The encoder for wgpu work, after everything recorded so far.
    pub(crate) fn wgpu(&mut self) -> &mut wgpu::CommandEncoder {
        if self.current.is_none() {
            self.current = Some(self.encoder());
        }
        self.current.as_mut().expect("made above")
    }

    /// Records `f` into an encoder of its own, after everything recorded so far.
    pub(crate) fn separate(&mut self, f: impl FnOnce(&mut wgpu::CommandEncoder)) {
        if let Some(e) = self.current.take() {
            self.done.push(e.finish());
        }
        let mut e = self.encoder();
        f(&mut e);
        self.done.push(e.finish());
    }

    /// The command buffers, in the order they must be submitted.
    pub(crate) fn finish(mut self) -> Vec<wgpu::CommandBuffer> {
        if let Some(e) = self.current.take() {
            self.done.push(e.finish());
        }
        self.done
    }
}
