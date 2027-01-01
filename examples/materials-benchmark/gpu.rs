use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use wgpu::util::DeviceExt;

use crate::{
    metrics::ns,
    scenario::{CELLS, Model, SIZE},
};

const STATE_BYTES: u64 = (CELLS * size_of::<u32>()) as u64;
const TIMESTAMP_BYTES: u64 = 16;
const WAIT: Duration = Duration::from_secs(5);

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    pub info: wgpu::AdapterInfo,
    timestamps: bool,
}

pub struct Run<'a> {
    gpu: &'a Gpu,
    grids: [wgpu::Buffer; 2],
    groups: [wgpu::BindGroup; 2],
    params: wgpu::Buffer,
    readback: wgpu::Buffer,
    timer: Option<Timer>,
    front: usize,
}

struct Timer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
}

pub struct Sample {
    pub submit_ns: u64,
    pub wait_read_ns: u64,
    pub compute_ns: Option<u64>,
}

fn buffer(device: &wgpu::Device, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage,
        mapped_at_creation: false,
    })
}

impl Gpu {
    pub async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await?;
        let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                ..Default::default()
            })
            .await?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("materials prototype"),
            source: wgpu::ShaderSource::Wgsl(include_str!("materials.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(error) = scope.pop().await {
            return Err(error.into());
        }
        Ok(Self {
            device,
            queue,
            pipeline,
            info: adapter.get_info(),
            timestamps: !features.is_empty(),
        })
    }

    pub fn run(&self, state: &[u32]) -> Run<'_> {
        use wgpu::BufferUsages as U;
        let device = &self.device;
        let grids = [
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(state),
                usage: U::STORAGE | U::COPY_SRC,
            }),
            buffer(device, STATE_BYTES, U::STORAGE | U::COPY_SRC),
        ];
        let params = buffer(device, 16, U::UNIFORM | U::COPY_DST);
        let groups = [0, 1].map(|front| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: grids[front].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: grids[1 - front].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                ],
            })
        });
        let timer = self.timestamps.then(|| Timer {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: buffer(device, TIMESTAMP_BYTES, U::QUERY_RESOLVE | U::COPY_SRC),
            readback: buffer(device, TIMESTAMP_BYTES, U::COPY_DST | U::MAP_READ),
        });
        Run {
            gpu: self,
            grids,
            groups,
            params,
            timer,
            front: 0,
            readback: buffer(device, STATE_BYTES, U::COPY_DST | U::MAP_READ),
        }
    }
}

impl Run<'_> {
    pub fn memory_bytes(&self) -> u64 {
        3 * STATE_BYTES + 16 + self.timer.as_ref().map_or(0, |_| 2 * TIMESTAMP_BYTES)
    }

    pub fn step(
        &mut self,
        model: Model,
        seed: u32,
        tick: u32,
        flow: bool,
        out: &mut [u32],
    ) -> Result<Sample, Box<dyn std::error::Error>> {
        let start = Instant::now();
        let gpu = self.gpu;
        gpu.queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&[model.id(), seed, tick, u32::from(flow)]),
        );
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let timestamp_writes =
                self.timer
                    .as_ref()
                    .map(|timer| wgpu::ComputePassTimestampWrites {
                        query_set: &timer.queries,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes,
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &self.groups[self.front], &[]);
            pass.dispatch_workgroups((SIZE / 16) as u32, (SIZE / 16) as u32, 1);
        }
        let next = 1 - self.front;
        encoder.copy_buffer_to_buffer(&self.grids[next], 0, &self.readback, 0, STATE_BYTES);
        if let Some(timer) = &self.timer {
            encoder.resolve_query_set(&timer.queries, 0..2, &timer.resolve, 0);
            encoder.copy_buffer_to_buffer(&timer.resolve, 0, &timer.readback, 0, TIMESTAMP_BYTES);
        }
        let submission = gpu
            .queue
            .submit([encoder.finish()])
            .ok_or("GPU submission failed")?;
        let submit_ns = ns(start.elapsed());
        let wait_start = Instant::now();
        let state_ready = map(&self.readback);
        let timer_ready = self.timer.as_ref().map(|timer| map(&timer.readback));
        gpu.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(WAIT),
        })?;
        state_ready.recv_timeout(WAIT)??;
        {
            let bytes = self.readback.get_mapped_range(..)?;
            out.copy_from_slice(bytemuck::cast_slice(&bytes));
        }
        self.readback.unmap();
        let wait_read_ns = ns(wait_start.elapsed());
        let compute_ns = if let (Some(timer), Some(ready)) = (&self.timer, timer_ready) {
            ready.recv_timeout(WAIT)??;
            let ticks = {
                let bytes = timer.readback.get_mapped_range(..)?;
                let values: &[u64] = bytemuck::cast_slice(&bytes);
                values[1].saturating_sub(values[0])
            };
            timer.readback.unmap();
            (ticks != 0)
                .then(|| (ticks as f64 * f64::from(gpu.queue.get_timestamp_period())) as u64)
        } else {
            None
        };
        self.front = next;
        Ok(Sample {
            submit_ns,
            wait_read_ns,
            compute_ns,
        })
    }
}

fn map(buffer: &wgpu::Buffer) -> mpsc::Receiver<Result<(), wgpu::BufferAsyncError>> {
    let (sender, receiver) = mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |status| {
        let _ = sender.send(status);
    });
    receiver
}
