//! One frame's video work on the GPU: the device and queue every stage uses, and the commands they record,
//! as command buffers submitted in order before the window's own. Most work is recorded with wgpu; a system API that encodes its own commands (MetalFX) gets an
//! encoder of its own in between, since wgpu does not allow raw commands in an encoder it records into.

use eframe::wgpu;

/// What every stage of the window's video path is given for a frame.
pub(crate) struct Commands<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    current: Option<wgpu::CommandEncoder>,
    done: Vec<wgpu::CommandBuffer>,
}

impl<'a> Commands<'a> {
    pub(crate) fn new(device: &'a wgpu::Device, queue: &'a wgpu::Queue) -> Self {
        Self { device, queue, current: None, done: Vec::new() }
    }

    pub(crate) fn device(&self) -> &'a wgpu::Device {
        self.device
    }

    pub(crate) fn queue(&self) -> &'a wgpu::Queue {
        self.queue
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
    // for a system upscaler that encodes raw commands (MetalFX), which not every system registers
    #[allow(dead_code)]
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
