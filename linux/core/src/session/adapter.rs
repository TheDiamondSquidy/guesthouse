//! Handlers for what the guest asks about the adapter, and for escapes.

use super::{Handled, Session, answer_status};
use crate::io_space::IoSpace;
use crate::tables::Allocation;
use guesthouse_backend::{
    Backend, BackendError, GuestBooks, GuestMemory, ProcessMemory, RegistryName, VendorQuery, VideoMemoryUse,
};
use guesthouse_messages::adapter::{
    ASYNC_MESSAGES, AdapterQuery, CAPS_DRIVER_MODEL, CapsQuery, DRIVER_MODEL_NUMBER, DisplayMode,
    FLIP_QUEUE_ANSWER_SIZE, IDENTITY_ANSWER_SIZE, IDENTITY_COPY_MODE_AT, INTERFACE_VERSION, IdentityAnswer,
    KEEP_CPU_VIEWS, OLDER_DRIVER_MODEL_CAPS, Offer, SetIoSpace, adapter_identity, description_answer,
    driver_caps, driver_model_number, flags_for_version, flip_queue, guest_adapter_id, node_description,
    node_of, open_adapter, physical_adapter_ids, segment_sizes,
};
use guesthouse_messages::address::{
    ReservationRequest, available_for_reservation, memory_answer, memory_group,
};
use guesthouse_messages::feature;
use guesthouse_messages::indirect;
use guesthouse_messages::queue::{DriverEscape, clock_answer};
use guesthouse_messages::registry::RegistryQuery;
use guesthouse_messages::wire::{align_up, pad_to, put_u32, put_u64, set_u32, u32_at};

/// What the guest's budget leaves free on the card, for the host and the daemon's own memory.
const CARD_MARGIN: u64 = 512 << 20;

use guesthouse_messages::{MessageHeader, Status};
use std::collections::HashMap;

/// The guest's CPU clock ticks in units of 100 ns.
const CPU_CLOCK_TICK_NANOS: u128 = 100;
const ESCAPE_ALIGN: u64 = 8;
const VIDEO_MEMORY_GROUP: u32 = 0;
const STATUS_SIZE: usize = 4;

/// Adapter queries answered with zeros when the vendor has nothing better: update status, feature
/// caps, a unique id, performance data, cross-adapter support.
const ZERO_ANSWERS: [u32; 8] = [11, 17, 22, 55, 60, 61, 62, 76];

const NO_IO_SPACE: BackendError = BackendError(std::borrow::Cow::Borrowed("no IO space yet"));

/// What each process holds, by its PID in the guest. A process the guest never named is left out,
/// as a list is no place for a handle of this side's.
fn memory_by_process(allocations: &HashMap<u32, Allocation>, pids: &HashMap<u32, u32>) -> Vec<ProcessMemory> {
    let mut held: HashMap<u32, u64> = HashMap::new();
    for allocation in allocations.values() {
        if let Some(&pid) = pids.get(&allocation.owner) {
            *held.entry(pid).or_default() += allocation.size;
        }
    }
    let mut processes: Vec<ProcessMemory> =
        held.into_iter().map(|(pid, bytes)| ProcessMemory { pid, bytes }).collect();
    processes.sort_unstable_by_key(|process| process.pid);
    processes
}

/// Sets how many bytes of the identity answer the guest gets, for trying out what an older guest
/// takes. Experimental, for Windows 10.
const IDENTITY_BYTES_VARIABLE: &str = "GUESTHOUSE_GPUPV_IDENTITY_BYTES";
/// What an older guest gets of the identity answer when nothing else is set: all but the host's
/// vGPU identifier at its end, which is a guess at the older layout.
const OLDER_IDENTITY_SIZE: usize = IDENTITY_ANSWER_SIZE - 8;

/// Sets the driver store copy mode the identity answer gives, which is 0 otherwise. Windows 10 asks
/// the host for the driver's files under 0; another mode may have it use its own copy in
/// HostDriverStore. Experimental, for Windows 10.
const COPY_MODE_VARIABLE: &str = "GUESTHOUSE_GPUPV_COPY_MODE";

fn copy_mode_override() -> Option<u32> {
    parse_number(&std::env::var(COPY_MODE_VARIABLE).ok()?)
}

/// A number as decimal, or as hexadecimal after `0x`.
fn parse_number(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

fn identity_bytes_override() -> Option<usize> {
    std::env::var(IDENTITY_BYTES_VARIABLE).ok()?.trim().parse().ok()
}

/// How much of the identity answer to send, when less than all of it: what was set, or for an
/// older guest, the guess at its layout.
fn identity_size(version: u32, set: Option<usize>) -> Option<usize> {
    match set {
        Some(size) => Some(size.min(IDENTITY_ANSWER_SIZE)),
        None if version < INTERFACE_VERSION => Some(OLDER_IDENTITY_SIZE),
        None => None,
    }
}

/// Sets the identity answer's flags outright, whatever the interface version: 0x40 asks the guest to
/// send without waiting for each reply, 0x20 to keep CPU views. Experimental, for trying them on
/// Windows 10.
const FLAGS_VARIABLE: &str = "GUESTHOUSE_GPUPV_FLAGS";

/// Sets the WDDM version an older guest is told, in the caps' spelling (0x2700), in place of
/// [`OLDER_DRIVER_MODEL_CAPS`]. Experimental, for Windows 10.
const WDDM_VARIABLE: &str = "GUESTHOUSE_GPUPV_WDDM";

impl<B: Backend, M: GuestMemory> Session<B, M> {
    /// The WDDM version to tell a guest older than this host's interface, in the caps' spelling, or
    /// nothing for a current guest, which is told this host's own.
    pub(super) fn older_driver_model(&self) -> Option<u32> {
        if self.interface_version >= INTERFACE_VERSION {
            return None;
        }
        Some(
            std::env::var(WDDM_VARIABLE)
                .ok()
                .and_then(|text| parse_number(&text))
                .unwrap_or(OLDER_DRIVER_MODEL_CAPS),
        )
    }

    pub(super) fn open_adapter(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        if let Some(id) = guest_adapter_id(message) {
            log::debug!("the guest calls the adapter {id:#x}");
            self.backend.adapter_opened(id);
        }
        if let Ok(offer) = Offer::parse(message) {
            log::info!(
                "the guest offers interface version {} (oldest it takes {}); this host speaks {INTERFACE_VERSION}",
                offer.version,
                offer.last_compatible
            );
        }
        self.interface_version = open_adapter(message, out)?;
        if self.interface_version < INTERFACE_VERSION {
            log::warn!(
                "the guest speaks an older interface, version {}, which is untested here",
                self.interface_version
            );
        }
        Ok(())
    }

    pub(super) fn adapter_identity(&self, out: &mut Vec<u8>) {
        let facts = self.backend.facts();
        let wanted = if self.config.async_messages { ASYNC_MESSAGES } else { 0 }
            | if self.config.keep_cpu_views { KEEP_CPU_VIEWS } else { 0 };
        let flags = match std::env::var(FLAGS_VARIABLE).ok().and_then(|text| parse_number(&text)) {
            Some(set) => {
                log::info!("identity flags set to {set:#x}, as {FLAGS_VARIABLE} says");
                set
            }
            None => flags_for_version(wanted, self.interface_version),
        };
        if flags != wanted {
            log::info!(
                "identity flags {wanted:#x} cut to {flags:#x} for interface version {}",
                self.interface_version
            );
        }
        let answer = IdentityAnswer {
            description: &facts.name,
            vendor: facts.card.vendor,
            device: facts.card.device,
            flags,
        };
        let start = out.len();
        adapter_identity(&answer, out);
        if let Some(mode) = copy_mode_override() {
            log::info!("identity: the driver store copy mode is set to {mode}");
            set_u32(out, start + IDENTITY_COPY_MODE_AT, mode);
        }
        if let Some(size) = identity_size(self.interface_version, identity_bytes_override()) {
            log::info!("identity answer cut from {IDENTITY_ANSWER_SIZE} to {size} bytes");
            out.truncate(start + size);
        }
    }

    pub(super) fn is_feature_enabled(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let asked = feature::asked(message)?;
        log::debug!("the guest asks whether feature {asked:#x} is on");
        feature::answer(asked, out);
        Ok(())
    }

    pub(super) fn set_io_space(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let request = SetIoSpace::parse(message)?;
        let placed = IoSpace::place(request.start, &self.memory.window()?);
        // Fence pages already live where the GPU was told, so moving them now would split the two.
        let moved = self.fences.block.is_some() && placed != self.io_space;
        let Some(placed) = placed.filter(|_| !moved) else {
            log::warn!("refused an IO space at {:#x}, {:#x} bytes", request.start, request.length);
            answer_status(Status::INVALID_PARAMETER, out);
            return Ok(());
        };
        self.io_space = Some(placed);
        log::debug!("IO space at {:#x}, {:#x} bytes", request.start, request.length);
        answer_status(Status::SUCCESS, out);
        Ok(())
    }

    /// The IO space, or a failure for a guest that hasn't placed one.
    pub(crate) fn placed_io_space(&self) -> Result<IoSpace, BackendError> {
        self.io_space.ok_or(NO_IO_SPACE)
    }

    pub(super) fn driver_escape(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let escape = DriverEscape::parse(message)?;
        out.extend_from_slice(escape.data);
        let ours = indirect::is_ours(escape.data);
        if !ours {
            let process = MessageHeader::process_of(message)?;
            let total = self.config.limits.video_told;
            let allocations = &self.allocations;
            let memory = || VideoMemoryUse { total, used: allocations.values().map(|one| one.size).sum() };
            let pids = &self.guest_pids;
            let processes = || memory_by_process(allocations, pids);
            self.backend.escape(process, out, &GuestBooks { memory: &memory, processes: &processes });
        }
        pad_to(out, align_up(escape.size as u64, ESCAPE_ALIGN) as usize);
        if ours {
            self.indirect_message(MessageHeader::process_of(message)?, out)?;
        }
        Ok(())
    }

    pub(super) fn query_driver_caps(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let query = CapsQuery::parse(message)?;
        let start = out.len();
        driver_caps(query, self.backend.facts().node_count, out)?;
        if query.kind == CapsQuery::GENERAL
            && let Some(caps) = self.older_driver_model()
            && out.len() >= start + CAPS_DRIVER_MODEL + 4
        {
            log::info!("caps: WDDM version {caps:#x} for interface version {}", self.interface_version);
            set_u32(out, start + CAPS_DRIVER_MODEL, caps);
        }
        Ok(())
    }

    pub(super) fn describe_node(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        node_description(node_of(message)?, out);
        Ok(())
    }

    pub(super) fn query_video_memory(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let group = memory_group(message)?;
        let process = MessageHeader::process_of(message)?;
        let reserved = self.reservations.get(&(process, group)).copied().unwrap_or(0);
        let usage = if group == VIDEO_MEMORY_GROUP {
            self.allocations.values().map(|allocation| allocation.size).sum()
        } else {
            0
        };
        let budget =
            if group == VIDEO_MEMORY_GROUP { self.video_budget_now() } else { self.group_budget(group) };
        memory_answer(budget, usage, reserved, out);
        Ok(())
    }

    /// The guest's video budget: the fixed one, or less when the card has less free than that. What
    /// the guest already has on the card counts as its own, and a margin is left for the host's
    /// desktop and the daemon's own memory, which the guest doesn't see: the usual one, or the
    /// card's reserve where that is larger, since an allocation that eats the reserve goes to
    /// system memory. A game that keeps to its budget then neither fills the card nor is moved off it.
    pub(super) fn video_budget_now(&self) -> u64 {
        let fixed = self.group_budget(VIDEO_MEMORY_GROUP);
        let Some(free) = self.backend.card_memory_free() else { return fixed };
        let kept = CARD_MARGIN.max(self.config.card_reserve);
        let room = self.video_in_use().saturating_add(free).saturating_sub(kept);
        fixed.min(room)
    }

    /// Keeps the amount a process asks to have kept, up to what a usage query says it may. Nothing
    /// is set aside: the number only comes back in the process's own usage queries.
    pub(super) fn change_video_memory_reservation(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let request = ReservationRequest::parse(message)?;
        let process = MessageHeader::process_of(message)?;
        if request.bytes > available_for_reservation(self.group_budget(request.group)) {
            answer_status(Status::INVALID_PARAMETER, out);
            return Ok(());
        }
        if request.bytes == 0 {
            self.reservations.remove(&(process, request.group));
        } else if self.reservations.len() < super::limits::MOST_KEYED
            || self.reservations.contains_key(&(process, request.group))
        {
            self.reservations.insert((process, request.group), request.bytes);
        } else {
            answer_status(Status::NO_MEMORY, out);
            return Ok(());
        }
        answer_status(Status::SUCCESS, out);
        Ok(())
    }

    pub(super) fn group_budget(&self, group: u32) -> u64 {
        let limits = self.config.limits;
        if group == VIDEO_MEMORY_GROUP { limits.video_budget } else { limits.system_budget }
    }

    /// The two clocks agree in speed but not in where they start, which is all the guest needs.
    /// The GPU's rate and value are in the ticks its timestamp queries count, as the backend says:
    /// the guest's `GetTimestampFrequency` is this rate.
    pub(super) fn query_clock(&mut self, out: &mut Vec<u8>) -> Handled {
        let cpu_clock = self.started.elapsed().as_nanos() / CPU_CLOCK_TICK_NANOS;
        let gpu = self.backend.gpu_timestamp_clock()?;
        clock_answer(gpu.hertz, gpu.ticks, cpu_clock as u64, out);
        Ok(())
    }

    pub(super) fn mark_device_failed(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let reason = u32_at(message, 0x1C)?;
        log::warn!("the guest marked a device as failed, reason {reason:#x}");
        answer_status(Status::SUCCESS, out);
        Ok(())
    }

    /// Offers a query to the vendor, and answers what is left from what the core knows.
    pub(super) fn query_adapter(&mut self, message: &[u8], out: &mut Vec<u8>) -> Handled {
        let query = AdapterQuery::parse(message)?;
        let process = MessageHeader::process_of(message)?;
        log::debug!("adapter query {} ({} bytes)", query.kind, query.size);
        let vendor_query = VendorQuery {
            kind: query.kind,
            size: query.size,
            data: query.data,
            process_is_32_bit: self.processes_32_bit.contains(&process),
            program: self.programs.get(&process).map_or("", String::as_str),
        };
        put_u32(out, Status::SUCCESS.0);
        let status = match self.backend.adapter_answer(&vendor_query, out) {
            Some(status) => status,
            None => self.neutral_adapter_answer(&query, out)?,
        };
        set_u32(out, 0, status.0);
        if status == Status::NOT_SUPPORTED {
            out.truncate(STATUS_SIZE);
        }
        Ok(())
    }

    fn neutral_adapter_answer(
        &mut self,
        query: &AdapterQuery<'_>,
        out: &mut Vec<u8>,
    ) -> Result<Status, super::Failure> {
        let facts = self.backend.facts();
        let limits = self.config.limits;
        match query.kind {
            AdapterQuery::SEGMENT_SIZES => {
                segment_sizes(limits.video_told, limits.system_budget, out);
            }
            AdapterQuery::FLIP_QUEUE if query.size == FLIP_QUEUE_ANSWER_SIZE => flip_queue(out),
            AdapterQuery::DRIVER_MODEL | AdapterQuery::DRIVER_MODEL_FOR_RENDER => {
                let number = self.older_driver_model().map_or(DRIVER_MODEL_NUMBER, driver_model_number);
                put_u32(out, number)
            }
            AdapterQuery::DRIVER_VERSION | AdapterQuery::USER_DRIVER_VERSION => {
                put_u64(out, facts.guest_driver_version)
            }
            AdapterQuery::DESCRIPTION => description_answer(&facts.name, query.size, out),
            AdapterQuery::PHYSICAL_ADAPTER_COUNT => put_u32(out, 1),
            AdapterQuery::PHYSICAL_ADAPTER_IDS => {
                physical_adapter_ids(facts.card.vendor, facts.card.device, facts.card.revision, out)
            }
            AdapterQuery::DIRECT_FLIP | AdapterQuery::CONSOLE_CAPS => pad_to(out, STATUS_SIZE + query.size),
            AdapterQuery::REGISTRY => return self.registry_answer(query.data, out),
            kind if ZERO_ANSWERS.contains(&kind) => pad_to(out, STATUS_SIZE + query.size),
            AdapterQuery::CURRENT_DISPLAY_MODE if query.size >= DisplayMode::ANSWER_SIZE => {
                // Only the display driver's open ring can answer. Saying what Basic Display has makes
                // Windows present to it far less often, and a viewer of that screen goes short of frames.
                let Some(mode) = self.display_mode() else {
                    log::debug!("no display mode to give");
                    return Ok(Status::NOT_SUPPORTED);
                };
                let source = u32_at(query.data, 0).unwrap_or(0);
                log::debug!("display mode for source {source}: {mode:?}");
                mode.answer(source, out);
                pad_to(out, STATUS_SIZE + query.size);
            }
            kind => {
                log::debug!("adapter query {kind} has no answer ({} bytes)", query.size);
                return Ok(Status::NOT_SUPPORTED);
            }
        }
        Ok(Status::SUCCESS)
    }

    fn registry_answer(&mut self, buffer: &[u8], out: &mut Vec<u8>) -> Result<Status, super::Failure> {
        let query = RegistryQuery::parse(buffer)?;
        let lookup = match &query.name {
            RegistryName::Value(name) => RegistryName::Value(name.to_lowercase()),
            path => path.clone(),
        };
        // Windows fails the lookup of a value that isn't there. A success with the buffer as it came
        // reads as a value found, which is how Direct3D 9 took it.
        let Some(value) = self.backend.registry_value(&lookup, query.value_type) else {
            log::debug!("no registry value for {:?}", query.name);
            query.unchanged(out);
            return Ok(Status::NOT_FOUND);
        };
        // A loader that asks for the wrong type tries the other when this fails.
        if value.value_type.is_some_and(|value_type| value_type != query.value_type) {
            query.unchanged(out);
            return Ok(Status::INVALID_PARAMETER);
        }
        query.answer(&value.bytes, out)?;
        Ok(Status::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allocation(owner: u32, size: u64) -> Allocation {
        Allocation { owner, size, ..Allocation::default() }
    }

    #[test]
    fn memory_is_added_up_by_guest_pid_and_a_nameless_process_is_left_out() {
        let allocations = HashMap::from([
            (1, allocation(0x10, 4096)),
            (2, allocation(0x10, 8192)),
            (3, allocation(0x20, 1)),
            (4, allocation(0x30, 7)),
        ]);
        let pids = HashMap::from([(0x10, 6600), (0x20, 1532)]);
        assert_eq!(
            memory_by_process(&allocations, &pids),
            [ProcessMemory { pid: 1532, bytes: 1 }, ProcessMemory { pid: 6600, bytes: 12288 }]
        );
    }
}

#[cfg(test)]
mod interface_version_tests {
    use super::*;

    #[test]
    fn a_copy_mode_reads_as_decimal_or_hex() {
        assert_eq!(parse_number(" 2 "), Some(2));
        assert_eq!(parse_number("0x10"), Some(16));
        assert_eq!(parse_number("two"), None);
    }

    #[test]
    fn a_current_guest_gets_the_whole_identity() {
        assert_eq!(identity_size(INTERFACE_VERSION, None), None);
    }

    #[test]
    fn an_older_guest_gets_the_older_layout_unless_told_otherwise() {
        assert_eq!(identity_size(27, None), Some(IDENTITY_ANSWER_SIZE - 8));
        assert_eq!(identity_size(27, Some(24)), Some(24));
        assert_eq!(identity_size(INTERFACE_VERSION, Some(10_000)), Some(IDENTITY_ANSWER_SIZE));
    }
}
