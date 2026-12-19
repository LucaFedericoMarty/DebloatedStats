//! Full load on one graphics card, with every result checked.
//!
//! The card is asked for short pieces of work, a few hundredths of a second
//! each, so that the desktop can draw in between and the driver never gives up
//! on us. Two pieces are always waiting, so the card has no pause.

mod pacing;

use crate::protocol::FromWorker;
use crate::worker::Workload;
use pacing::{Card, Pacer, SMALLEST, choose, memory_size};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// Invocations per workgroup, as in the shader.
const GROUP: u32 = 64;
/// Different inputs, as in the shader.
const CLASSES: usize = 16;
/// The driver must answer within this time, far longer than any piece takes.
const PATIENCE: Duration = Duration::from_secs(5);
/// Size of `Tally` in the shader: four counters and 64 learned results.
const TALLY_SIZE: u64 = 4 * 4 + 64 * 4;

/// The right results of `whole_numbers`, worked out while compiling.
const ANSWERS: [u32; CLASSES] = {
    let mut answers = [0; CLASSES];
    let mut class = 0;
    while class < CLASSES {
        answers[class] = whole_numbers(class as u32 + 1, 32);
        class += 1;
    }
    answers
};

/// The same calculation as in the shader: 16 rounds of 2.
const fn whole_numbers(start: u32, rounds: u32) -> u32 {
    let mut v = start;
    let mut i = 0;
    while i < rounds {
        v = (v ^ (v >> 15)).wrapping_mul(0x2c1b_3c6d);
        v = (v ^ (v >> 12))
            .wrapping_mul(0x297a_2d39)
            .wrapping_add(0x9e37_79b9);
        i += 1;
    }
    v
}

fn shader() -> String {
    let answers: Vec<String> = ANSWERS.iter().map(|a| format!("{a}u")).collect();
    let answers = answers.join(", ");
    format!(
        "const ANSWERS = array<u32, {CLASSES}>({answers});\n{}",
        include_str!("stress.wgsl")
    )
}

pub struct GpuWorkload {
    pci_address: String,
    /// Free graphics memory in bytes, if known.
    free_memory: Option<u64>,
}

impl GpuWorkload {
    pub fn new(pci_address: &str, free_memory: Option<u64>) -> GpuWorkload {
        GpuWorkload {
            pci_address: pci_address.into(),
            free_memory,
        }
    }
}

/// Why the test cannot go on.
#[derive(Debug)]
enum Problem {
    /// It could not be set up, or the program made a mistake.
    Failed(String),
    WrongResult(String),
    DeviceLost,
}

impl Workload for GpuWorkload {
    fn run(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>) {
        let lost = Arc::new(AtomicBool::new(false));
        let outcome = guarded(&lost, || {
            let mut session = Session::open(&self.pci_address, self.free_memory, lost.clone())?;
            let result = session
                .prepare(stop)
                .and_then(|()| session.work(stop, events));
            // Closing a card that hangs waits for it without a time limit, and
            // would hold up the report below. The process ends right after this,
            // and the system then frees everything.
            std::mem::forget(session);
            result
        });
        let _ = events.send(match outcome {
            Ok(()) => FromWorker::Checked,
            Err(Problem::Failed(detail)) => FromWorker::Failed { detail },
            Err(Problem::WrongResult(detail)) => FromWorker::CalcError { detail },
            Err(Problem::DeviceLost) => FromWorker::DeviceLost,
        });
    }
}

/// Runs the test, and turns a crash into something that can be reported.
fn guarded(lost: &AtomicBool, test: impl FnOnce() -> Result<(), Problem>) -> Result<(), Problem> {
    // Nothing the test touched is used after a crash, so it cannot be seen in a
    // half-changed state.
    let outcome = panic::catch_unwind(AssertUnwindSafe(test));
    match outcome {
        Ok(result) => result,
        // wgpu crashes on purpose when the card disappears while it waits.
        Err(_) if lost.load(Ordering::SeqCst) => Err(Problem::DeviceLost),
        Err(_) => Err(Problem::Failed("the graphics test crashed".into())),
    }
}

/// One of the pieces of work that take turns.
struct Slot {
    plan: wgpu::Buffer,
    tally: wgpu::Buffer,
    readback: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    mapped: Option<Receiver<bool>>,
    submission: Option<wgpu::SubmissionIndex>,
    groups: u32,
}

/// The results of one piece, as the shader wrote them.
struct Tally {
    done: u32,
    wrong_whole_numbers: u32,
    wrong_fractions: u32,
    wrong_memory: u32,
    learned: Vec<u32>,
}

struct Session {
    device: wgpu::Device,
    queue: wgpu::Queue,
    fill: wgpu::ComputePipeline,
    work: wgpu::ComputePipeline,
    expected: wgpu::Buffer,
    slots: [Slot; 2],
    /// Number of vec4s in the test memory.
    memory_length: u32,
    lost: Arc<AtomicBool>,
    mistakes: Receiver<String>,
}

impl Session {
    fn open(
        pci_address: &str,
        free_memory: Option<u64>,
        lost: Arc<AtomicBool>,
    ) -> Result<Session, Problem> {
        let backends = wgpu::Backends::VULKAN;
        let mut description = wgpu::InstanceDescriptor::new_without_display_handle();
        description.backends = backends;
        description.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(description);
        let mut adapters = pollster::block_on(instance.enumerate_adapters(backends));
        let cards: Vec<Card> = adapters
            .iter()
            .map(|adapter| {
                let info = adapter.get_info();
                Card {
                    name: info.name,
                    pci_address: info.device_pci_bus_id,
                    software: info.device_type == wgpu::DeviceType::Cpu,
                }
            })
            .collect();
        let adapter = adapters.swap_remove(choose(&cards, pci_address).map_err(Problem::Failed)?);

        let available = adapter.limits();
        let limits = wgpu::Limits {
            max_buffer_size: available.max_buffer_size,
            max_storage_buffer_binding_size: available.max_storage_buffer_binding_size,
            ..wgpu::Limits::default()
        };
        let largest = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let request = wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&request))
            .map_err(|e| Problem::Failed(format!("the graphics card refused: {e}")))?;

        let was_lost = lost.clone();
        device.set_device_lost_callback(move |reason, _| {
            // Closing the device at the end is reported here too.
            if reason != wgpu::DeviceLostReason::Destroyed {
                was_lost.store(true, Ordering::SeqCst);
            }
        });
        let (report, mistakes) = mpsc::channel();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            let _ = report.send(error.to_string());
        }));

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(shader().into()),
        });
        let storage =
            |binding, read_only| (binding, wgpu::BufferBindingType::Storage { read_only });
        let entries = [
            (0, wgpu::BufferBindingType::Uniform),
            storage(1, false),
            storage(2, true),
            storage(3, false),
        ]
        .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = |entry_point| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        };

        // Both are powers of two, or rounded down to one, so the length is too.
        let largest = 1 << largest.max(1).ilog2();
        let memory_bytes = memory_size(free_memory).min(largest);
        let buffer = |size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let memory = buffer(memory_bytes, wgpu::BufferUsages::STORAGE);
        let copy_to = wgpu::BufferUsages::COPY_DST;
        let expected = buffer(CLASSES as u64 * 4, wgpu::BufferUsages::STORAGE | copy_to);
        let slots = [(); 2].map(|()| {
            let plan = buffer(16, wgpu::BufferUsages::UNIFORM | copy_to);
            let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
            let tally = buffer(TALLY_SIZE, storage | copy_to);
            let readback = buffer(TALLY_SIZE, wgpu::BufferUsages::MAP_READ | copy_to);
            let bound = [&plan, &memory, &expected, &tally];
            let entries: Vec<_> = (0..)
                .zip(bound)
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &entries,
            });
            Slot {
                plan,
                tally,
                readback,
                bindings,
                mapped: None,
                submission: None,
                groups: 0,
            }
        });

        Ok(Session {
            fill: pipeline("fill"),
            work: pipeline("work"),
            device,
            queue,
            expected,
            slots,
            memory_length: (memory_bytes / 16) as u32,
            lost,
            mistakes,
        })
    }

    /// Fills the memory, and finds out what this card gets for fractions. Those
    /// can differ between models, but must always be the same on one card.
    fn prepare(&mut self, stop: &AtomicBool) -> Result<(), Problem> {
        let per_group = GROUP * 16;
        let all = self.memory_length.div_ceil(per_group);
        let mut filled = 0;
        while filled < all && !stop.load(Ordering::Relaxed) {
            let groups = (all - filled).min(1024);
            self.send(0, true, groups, filled * per_group, false)?;
            self.receive(0)?;
            filled += groups;
        }

        // The memory is not filled, so anything checked now would look wrong.
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }

        let mut agreed: Option<Vec<u32>> = None;
        for _ in 0..3 {
            self.send(0, false, 1, 0, true)?;
            let tally = self.receive(0)?;
            check(&tally, GROUP)?;
            let (first, rest) = tally.learned.split_at(CLASSES);
            let same = rest.chunks(CLASSES).all(|other| other == first)
                && agreed.as_ref().is_none_or(|before| before == first);
            if !same {
                let detail = "the same calculation gave different results";
                return Err(Problem::WrongResult(detail.into()));
            }
            agreed = Some(first.to_vec());
        }
        let bytes: Vec<u8> = agreed
            .unwrap_or_default()
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        self.queue.write_buffer(&self.expected, 0, &bytes);
        Ok(())
    }

    fn work(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>) -> Result<(), Problem> {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut pacer = Pacer::default();
        let mut size = SMALLEST;
        let mut offset = 0u32;
        let mut send_next = |card: &mut Session, slot: usize, size: u32| {
            let here = offset;
            offset = offset.wrapping_add(size.wrapping_mul(GROUP * 16));
            card.send(slot, false, size, here, false)
        };
        send_next(self, 0, size)?;
        send_next(self, 1, size)?;
        let mut last_done = Instant::now();
        let mut last_report = Instant::now();
        for (slot, blocks) in (0..self.slots.len()).cycle().zip(1u64..) {
            let groups = self.slots[slot].groups;
            let tally = self.receive(slot)?;
            check(&tally, groups * GROUP)?;
            // Pieces run one after the other, so the time since the previous one
            // ended is the time this one took.
            size = pacer.next(groups, last_done.elapsed());
            last_done = Instant::now();
            if last_report.elapsed() >= Duration::from_millis(100) {
                last_report = Instant::now();
                let _ = events.send(FromWorker::Progress { blocks });
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            send_next(self, slot, size)?;
        }
        Ok(())
    }

    /// Sends one piece of work, without waiting for it.
    fn send(
        &mut self,
        slot: usize,
        fill: bool,
        groups: u32,
        offset: u32,
        learn: bool,
    ) -> Result<(), Problem> {
        self.still_fine()?;
        let slot = &mut self.slots[slot];
        let plan = [self.memory_length, offset, u32::from(learn), 0];
        let plan: Vec<u8> = plan.iter().flat_map(|n| n.to_le_bytes()).collect();
        self.queue.write_buffer(&slot.plan, 0, &plan);

        let mut commands = self.device.create_command_encoder(&Default::default());
        commands.clear_buffer(&slot.tally, 0, None);
        {
            let mut pass = commands.begin_compute_pass(&Default::default());
            pass.set_pipeline(if fill { &self.fill } else { &self.work });
            pass.set_bind_group(0, &slot.bindings, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        commands.copy_buffer_to_buffer(&slot.tally, 0, &slot.readback, 0, TALLY_SIZE);
        slot.submission = Some(self.queue.submit([commands.finish()]));
        let (done, mapped) = mpsc::channel();
        slot.readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = done.send(result.is_ok());
            });
        slot.mapped = Some(mapped);
        slot.groups = groups;
        Ok(())
    }

    /// Waits for a piece of work and reads its results.
    fn receive(&mut self, slot: usize) -> Result<Tally, Problem> {
        let slot = &mut self.slots[slot];
        let waited = self.device.poll(wgpu::PollType::Wait {
            submission_index: slot.submission.take(),
            timeout: Some(PATIENCE),
        });
        let mapped = slot.mapped.take().is_some_and(|m| m.try_recv() == Ok(true));
        if waited.is_err() || !mapped {
            self.still_fine()?;
            return Err(Problem::DeviceLost);
        }
        let numbers: Vec<u32> = {
            let view = slot.readback.get_mapped_range(..);
            let view = view.map_err(|e| Problem::Failed(format!("no results to read: {e}")))?;
            view.as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_le_bytes(*bytes))
                .collect()
        };
        slot.readback.unmap();
        self.still_fine()?;
        Ok(Tally {
            done: numbers[0],
            wrong_whole_numbers: numbers[1],
            wrong_fractions: numbers[2],
            wrong_memory: numbers[3],
            learned: numbers[4..].to_vec(),
        })
    }

    fn still_fine(&self) -> Result<(), Problem> {
        if self.lost.load(Ordering::SeqCst) {
            return Err(Problem::DeviceLost);
        }
        match self.mistakes.try_recv() {
            Ok(mistake) => Err(Problem::Failed(mistake)),
            Err(_) => Ok(()),
        }
    }
}

/// Makes sure that all the work was done, and done right.
fn check(tally: &Tally, expected: u32) -> Result<(), Problem> {
    let wrong = [
        (tally.wrong_whole_numbers, "with whole numbers"),
        (tally.wrong_fractions, "with fractions"),
        (tally.wrong_memory, "in graphics memory"),
    ];
    let mut found: Vec<String> = wrong
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} of {expected} results wrong {what}"))
        .collect();
    if tally.done != expected {
        found.push(format!(
            "only {} of {expected} calculations were done",
            tally.done
        ));
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(Problem::WrongResult(found.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally() -> Tally {
        Tally {
            done: 640,
            wrong_whole_numbers: 0,
            wrong_fractions: 0,
            wrong_memory: 0,
            learned: Vec::new(),
        }
    }

    #[test]
    fn results_must_be_complete_and_right() {
        assert!(check(&tally(), 640).is_ok());
        for (bad, part) in [
            (
                Tally {
                    done: 639,
                    ..tally()
                },
                "only 639 of 640",
            ),
            (Tally { done: 0, ..tally() }, "only 0 of 640"),
            (
                Tally {
                    wrong_whole_numbers: 1,
                    ..tally()
                },
                "whole numbers",
            ),
            (
                Tally {
                    wrong_fractions: 2,
                    ..tally()
                },
                "fractions",
            ),
            (
                Tally {
                    wrong_memory: 3,
                    ..tally()
                },
                "graphics memory",
            ),
        ] {
            match check(&bad, 640) {
                Err(Problem::WrongResult(detail)) => assert!(detail.contains(part), "{detail}"),
                _ => panic!("{part} was not noticed"),
            }
        }
    }

    #[test]
    fn every_input_has_its_own_answer() {
        for (i, answer) in ANSWERS.iter().enumerate() {
            assert!(!ANSWERS[..i].contains(answer));
        }
    }

    #[test]
    fn the_shader_is_valid() {
        let module = naga::front::wgsl::parse_str(&shader())
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&shader())));
        let everything = naga::valid::ValidationFlags::all();
        let mut validator =
            naga::valid::Validator::new(everything, naga::valid::Capabilities::empty());
        validator.validate(&module).unwrap();
    }

    #[test]
    fn a_crash_after_losing_the_card_is_a_lost_card() {
        let lost = AtomicBool::new(true);
        let outcome = guarded(&lost, || panic!("wgpu does this when the card is gone"));
        assert!(matches!(outcome, Err(Problem::DeviceLost)), "{outcome:?}");
    }

    #[test]
    fn any_other_crash_is_a_failure_of_the_program() {
        let outcome = guarded(&AtomicBool::new(false), || panic!("a bug"));
        assert!(matches!(outcome, Err(Problem::Failed(_))), "{outcome:?}");
        assert!(guarded(&AtomicBool::new(false), || Ok(())).is_ok());
    }

    #[test]
    fn a_missing_card_is_explained() {
        let (events, heard) = mpsc::channel();
        GpuWorkload::new("ffff:ff:ff.f", None).run(&AtomicBool::new(false), &events);
        assert!(matches!(heard.try_recv(), Ok(FromWorker::Failed { .. })));
    }

    /// Needs a real card, so it is not part of the normal checks. Sends a few
    /// pieces of well under a millisecond: `DS_GPU=<PCI address> cargo test -p
    /// ds-stress one_tiny_piece -- --ignored`.
    #[test]
    #[ignore = "needs a graphics card"]
    fn one_tiny_piece_is_right_and_damage_is_found() {
        let address = std::env::var("DS_GPU").unwrap();
        let mut card = match Session::open(&address, None, Arc::default()) {
            Ok(card) => card,
            Err(problem) => panic!("could not open {address}: {problem:?}"),
        };
        // Stopped before the memory is filled: nothing to complain about.
        let stopped = AtomicBool::new(true);
        let (events, _heard) = mpsc::channel();
        assert!(card.prepare(&stopped).is_ok());
        assert!(card.work(&stopped, &events).is_ok());

        assert!(card.prepare(&AtomicBool::new(false)).is_ok());
        let piece = |card: &mut Session| {
            assert!(card.send(0, false, 8, 0, false).is_ok());
            let Ok(tally) = card.receive(0) else {
                panic!("no answer")
            };
            tally
        };
        let good = piece(&mut card);
        assert!(check(&good, 8 * GROUP).is_ok());
        // Expect something else for one input: exactly those results are "wrong".
        card.queue.write_buffer(&card.expected, 0, &[0; 4]);
        let bad = piece(&mut card);
        assert_eq!((bad.done, bad.wrong_fractions), (512, 32));
        assert_eq!((bad.wrong_whole_numbers, bad.wrong_memory), (0, 0));
    }
}
