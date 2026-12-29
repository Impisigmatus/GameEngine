use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

const TIMESTAMPS: u32 = 4;
const BUFFER_SIZE: u64 = TIMESTAMPS as u64 * 8;
const SLOTS: usize = 3;

/// GPU durations from one presented frame, excluding CPU submission and VSync.
#[derive(Clone, Copy, Debug)]
pub struct GpuFrameProfile {
    pub main_pass: Duration,
    pub shadow_mask: Option<Duration>,
}

struct Slot {
    readback: wgpu::Buffer,
    pending: Option<(Receiver<bool>, bool)>,
}

pub(super) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    slots: [Slot; SLOTS],
}

impl GpuTimer {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: BUFFER_SIZE,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("frame timestamp queries"),
                ty: wgpu::QueryType::Timestamp,
                count: TIMESTAMPS,
            }),
            resolved: buffer(
                "resolved frame timestamps",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            slots: std::array::from_fn(|_| Slot {
                readback: buffer(
                    "frame timestamp readback",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
                pending: None,
            }),
        }
    }

    pub(super) fn available_slot(&self) -> Option<usize> {
        self.slots.iter().position(|slot| slot.pending.is_none())
    }

    pub(super) fn writes(&self, begin: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(begin),
            end_of_pass_write_index: Some(begin + 1),
        }
    }

    pub(super) fn resolve(&self, encoder: &mut wgpu::CommandEncoder, slot: usize, shadows: bool) {
        let count = if shadows { TIMESTAMPS } else { 2 };
        encoder.resolve_query_set(&self.queries, 0..count, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(
            &self.resolved,
            0,
            &self.slots[slot].readback,
            0,
            u64::from(count) * 8,
        );
    }

    pub(super) fn map(&mut self, slot: usize, shadows: bool) {
        let (sender, receiver) = mpsc::channel();
        let slot = &mut self.slots[slot];
        slot.readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = sender.send(result.is_ok());
            });
        slot.pending = Some((receiver, shadows));
    }

    pub(super) fn samples(&mut self, period: f32) -> Vec<GpuFrameProfile> {
        let mut samples = Vec::new();
        for slot in &mut self.slots {
            let Some((receiver, shadows)) = &slot.pending else {
                continue;
            };
            match receiver.try_recv() {
                Ok(true) => {
                    let bytes = slot.readback.get_mapped_range(..).expect("mapped readback");
                    let read = |index: usize| {
                        u64::from_ne_bytes(
                            bytes[index * 8..index * 8 + 8]
                                .try_into()
                                .expect("query timestamp"),
                        )
                    };
                    let duration = |index| {
                        Duration::from_secs_f64(
                            read(index + 1).saturating_sub(read(index)) as f64
                                * f64::from(period)
                                * 1e-9,
                        )
                    };
                    samples.push(GpuFrameProfile {
                        main_pass: duration(0),
                        shadow_mask: shadows.then(|| duration(2)),
                    });
                    drop(bytes);
                    slot.readback.unmap();
                    slot.pending = None;
                }
                Ok(false) | Err(TryRecvError::Disconnected) => slot.pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        samples
    }
}
