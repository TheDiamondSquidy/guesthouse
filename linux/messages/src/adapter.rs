//! Opening the adapter, and what the guest asks about it.

use crate::wire::{
    Malformed, clamped, declared_size, pad_to, put_u32, put_u64, put_utf16_field, set_u32, set_u64, u32_at,
    u64_at,
};
use crate::{HEADER_SIZE, Status};

// The host's side of the interface: the handle it gives the adapter and the identifiers the guest
// keeps. Any value would do for the handle and the adapter id, as only this host reads them back.
const HOST_ADAPTER_HANDLE: u32 = 0x4000_0000;
/// The newest interface version this host speaks, the one Windows 11 offers.
pub const INTERFACE_VERSION: u32 = 40;
/// The interface version that brought [`ASYNC_MESSAGES`].
const ASYNC_MESSAGES_VERSION: u32 = 40;
/// The interface version that brought [`KEEP_CPU_VIEWS`].
const KEEP_CPU_VIEWS_VERSION: u32 = 0x21;
const DRIVER_INTERFACE_VERSION: u32 = 0xF003;
const ADAPTER_ID: (u32, u32) = (0x0000_0ABC, 0x0000_0001);
/// Where the guest's offer gives the identifier its own Windows chose for the adapter.
const GUEST_ADAPTER_ID_AT: usize = HEADER_SIZE + 8;

/// Set in the identity answer to let the guest send submissions, waits and signals without
/// waiting for each reply. Needs interface version 40.
pub const ASYNC_MESSAGES: u32 = 0x40;

/// Set in the identity answer to have the guest keep the CPU view of a locked allocation until the
/// allocation goes, instead of taking it away at the last unlock, as a native driver's memory manager
/// does. Programs and drivers that read through a pointer after unlocking need it. The guest then
/// sends every lock and uses only the first answer's address, which the host keeps for the
/// allocation's life. Needs interface version 0x21.
pub const KEEP_CPU_VIEWS: u32 = 0x20;

const DESCRIPTION_CHARS: usize = 80;
const HARDWARE_ID_CHARS: usize = 260;

/// What the guest offered when it opened the adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    /// The newest interface version the guest speaks.
    pub version: u32,
    /// The oldest version it can still work with.
    pub last_compatible: u32,
}

impl Offer {
    pub fn parse(message: &[u8]) -> Result<Self, Malformed> {
        Ok(Self {
            version: u32_at(message, HEADER_SIZE)?,
            last_compatible: u32_at(message, HEADER_SIZE + 4)?,
        })
    }

    /// The version both sides speak: the guest's own when it is older than this host's, as
    /// Windows 10's is, and this host's otherwise.
    pub fn agreed(&self) -> u32 {
        if self.version == 0 { INTERFACE_VERSION } else { self.version.min(INTERFACE_VERSION) }
    }
}

/// Answers the guest's offer of an interface version with the version both sides speak, and gives
/// that version back.
pub fn open_adapter(message: &[u8], out: &mut Vec<u8>) -> Result<u32, Malformed> {
    let offer = Offer::parse(message)?;
    let agreed = offer.agreed();
    put_u32(out, HOST_ADAPTER_HANDLE);
    put_u32(out, Status::SUCCESS.0);
    put_u32(out, agreed);
    put_u32(out, offer.last_compatible);
    Ok(agreed)
}

/// The flags of `flags` the guest can take at interface version `version`: an older guest is told
/// of nothing it doesn't know.
pub fn flags_for_version(flags: u32, version: u32) -> u32 {
    let mut kept = flags;
    if version < ASYNC_MESSAGES_VERSION {
        kept &= !ASYNC_MESSAGES;
    }
    if version < KEEP_CPU_VIEWS_VERSION {
        kept &= !KEEP_CPU_VIEWS;
    }
    kept
}

/// The identifier the guest's Windows gave the adapter, which its programs see, if the offer has it.
pub fn guest_adapter_id(message: &[u8]) -> Option<u64> {
    u64_at(message, GUEST_ADAPTER_ID_AT).ok()
}

/// What the guest is told the adapter is.
pub struct IdentityAnswer<'a> {
    pub description: &'a str,
    pub vendor: u16,
    pub device: u16,
    pub flags: u32,
}

/// Where the identity answer says how the guest gets the driver's files: its second word, after the
/// device types.
pub const IDENTITY_COPY_MODE_AT: usize = 4;

/// The whole identity answer, as an interface-40 guest takes it.
pub const IDENTITY_ANSWER_SIZE: usize = 16 + 8 + DESCRIPTION_CHARS * 2 + HARDWARE_ID_CHARS * 2 + 8;

pub fn adapter_identity(answer: &IdentityAnswer<'_>, out: &mut Vec<u8>) {
    put_u32(out, 0);
    put_u32(out, 0);
    put_u32(out, DRIVER_INTERFACE_VERSION);
    put_u32(out, answer.flags);
    put_adapter_id(out);
    put_utf16_field(out, answer.description, DESCRIPTION_CHARS);
    let hardware_id = format!("PCI\\VEN_{:04X}&DEV_{:04X}", answer.vendor, answer.device);
    put_utf16_field(out, &hardware_id, HARDWARE_ID_CHARS);
    put_adapter_id(out);
}

fn put_adapter_id(out: &mut Vec<u8>) {
    put_u32(out, ADAPTER_ID.0);
    put_u32(out, ADAPTER_ID.1);
}

/// Where the guest placed the shared IO space.
pub struct SetIoSpace {
    pub start: u64,
    pub length: u64,
}

impl SetIoSpace {
    pub fn parse(message: &[u8]) -> Result<Self, Malformed> {
        Ok(Self { start: u64_at(message, HEADER_SIZE)?, length: u64_at(message, HEADER_SIZE + 8)? })
    }
}

/// The driver capability queries the guest's scheduler and memory manager make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapsQuery {
    pub kind: u32,
    pub out_size: usize,
}

impl CapsQuery {
    pub const GENERAL: u32 = 1;
    pub const GPU_PAGING: u32 = 13;
    pub const PAGE_TABLE_LEVEL: u32 = 14;
    pub const PHYSICAL_ADAPTER: u32 = 15;

    pub fn parse(message: &[u8]) -> Result<Self, Malformed> {
        Ok(Self { kind: u32_at(message, HEADER_SIZE)?, out_size: declared_size(message, HEADER_SIZE + 8)? })
    }
}

/// The host's page tables as the guest should picture them. The guest never builds real ones here,
/// but it refuses an adapter that describes none.
pub const GPU_ADDRESS_BITS: u32 = 48;
const PAGE_TABLE_LEVELS: u32 = 4;
const PAGE_TABLE_INDEX_BITS: u32 = 9;
const PAGE_TABLE_BYTES: u32 = 0x1000;
const READ_ONLY_AND_NO_EXECUTE: u32 = 0x3;

const CAPS_HIGHEST_ADDRESS: usize = 0x00;
const CAPS_ALLOCATION_SLOTS: usize = 0x08;
const CAPS_POINTER_SIZE: usize = 0x18;
const CAPS_QUEUED_FLIPS: usize = 0x38;
const CAPS_SCHEDULER: usize = 0x40;
const CAPS_MEMORY_MANAGER: usize = 0x44;
const CAPS_ASYMMETRIC_NODES: usize = 0x48;
/// Where the general caps give the WDDM version.
pub const CAPS_DRIVER_MODEL: usize = 0x150;

const SCHEDULER_MULTIPLE_ENGINES: u32 = 1 << 0;
const SCHEDULER_PREEMPTION: u32 = 1 << 2;
const SCHEDULER_NO_COMMAND_PATCHING: u32 = 1 << 3;
/// The guest's kernel refuses a cross-adapter allocation from a card that doesn't say this, and a
/// heap of a program's own memory is one.
const MEMORY_CROSS_ADAPTER: u32 = 1 << 4;
const MEMORY_VIRTUAL_ADDRESSING: u32 = 1 << 5;
const MEMORY_GPU_PAGING: u32 = 1 << 6;
const MEMORY_PARAVIRTUAL: u32 = 1 << 10;

const HIGHEST_ACCEPTABLE_ADDRESS: u64 = (1 << 48) - 1;
const ALLOCATION_SLOTS: u32 = 0x10_0000;
const LARGEST_POINTER: u32 = 256;
/// The driver model version as this query spells it.
const DRIVER_MODEL_CAPS: u32 = 0x3000;

/// Writes the answer to `query`. An answer needs room for its fields, so a guest that asks for
/// too few bytes gets `Malformed`.
pub fn driver_caps(query: CapsQuery, node_count: u32, out: &mut Vec<u8>) -> Result<(), Malformed> {
    let start = out.len();
    out.resize(start + query.out_size, 0);
    let answer = &mut out[start..];
    let needed = match query.kind {
        CapsQuery::GENERAL => CAPS_DRIVER_MODEL + 4,
        CapsQuery::GPU_PAGING | CapsQuery::PAGE_TABLE_LEVEL => 20,
        CapsQuery::PHYSICAL_ADAPTER => 8,
        _ => 0,
    };
    if answer.len() < needed {
        return Err(Malformed);
    }
    match query.kind {
        CapsQuery::GENERAL => {
            set_u64(answer, CAPS_HIGHEST_ADDRESS, HIGHEST_ACCEPTABLE_ADDRESS);
            set_u32(answer, CAPS_ALLOCATION_SLOTS, ALLOCATION_SLOTS);
            set_u32(answer, CAPS_POINTER_SIZE, LARGEST_POINTER);
            set_u32(answer, CAPS_POINTER_SIZE + 4, LARGEST_POINTER);
            set_u32(answer, CAPS_QUEUED_FLIPS, 1);
            let scheduler = SCHEDULER_MULTIPLE_ENGINES | SCHEDULER_PREEMPTION | SCHEDULER_NO_COMMAND_PATCHING;
            set_u32(answer, CAPS_SCHEDULER, scheduler);
            let memory =
                MEMORY_CROSS_ADAPTER | MEMORY_VIRTUAL_ADDRESSING | MEMORY_GPU_PAGING | MEMORY_PARAVIRTUAL;
            set_u32(answer, CAPS_MEMORY_MANAGER, memory);
            set_u32(answer, CAPS_ASYMMETRIC_NODES, 1);
            set_u32(answer, CAPS_DRIVER_MODEL, DRIVER_MODEL_CAPS);
        }
        CapsQuery::GPU_PAGING => {
            set_u32(answer, 0, READ_ONLY_AND_NO_EXECUTE);
            set_u32(answer, 8, GPU_ADDRESS_BITS);
            set_u32(answer, 12, PAGE_TABLE_BYTES);
            set_u32(answer, 16, PAGE_TABLE_LEVELS);
        }
        CapsQuery::PAGE_TABLE_LEVEL => {
            set_u32(answer, 0, PAGE_TABLE_INDEX_BITS);
            set_u32(answer, 12, PAGE_TABLE_BYTES);
            set_u32(answer, 16, PAGE_TABLE_BYTES);
        }
        CapsQuery::PHYSICAL_ADAPTER => set_u32(answer, 0, node_count),
        _ => {}
    }
    Ok(())
}

const NODE_ANSWER_SIZE: usize = 0x50;
const NODE_ENGINE: usize = 0x00;
const NODE_NAME: usize = 0x04;
const NODE_NAME_CHARS: usize = 32;
const NODE_GPU_PAGING: usize = 0x48;
const ENGINE_3D: u32 = 1;
const ENGINE_COPY: u32 = 6;

/// Which node the guest asks about.
pub fn node_of(message: &[u8]) -> Result<u32, Malformed> {
    u32_at(message, HEADER_SIZE)
}

/// Describes an engine node: the first draws and the rest copy. The status closes the answer.
pub fn node_description(node: u32, out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start + NODE_NAME, 0);
    let (engine, name) = if node == 0 { (ENGINE_3D, "3D") } else { (ENGINE_COPY, "Copy") };
    set_u32(&mut out[start..], NODE_ENGINE, engine);
    put_utf16_field(out, name, NODE_NAME_CHARS);
    pad_to(out, start + NODE_ANSWER_SIZE);
    out[start + NODE_GPU_PAGING] = 1;
}

/// An adapter query: its kind, and the guest's buffer, which also carries any input.
#[derive(Debug, Clone, Copy)]
pub struct AdapterQuery<'a> {
    pub kind: u32,
    pub size: usize,
    pub data: &'a [u8],
}

impl<'a> AdapterQuery<'a> {
    pub const SEGMENT_SIZES: u32 = 3;
    pub const FLIP_QUEUE: u32 = 5;
    pub const CURRENT_DISPLAY_MODE: u32 = 9;
    pub const DRIVER_MODEL: u32 = 13;
    pub const DIRECT_FLIP: u32 = 19;
    pub const CONSOLE_CAPS: u32 = 27;
    pub const PHYSICAL_ADAPTER_COUNT: u32 = 30;
    pub const PHYSICAL_ADAPTER_IDS: u32 = 31;
    pub const REGISTRY: u32 = 48;
    pub const DRIVER_VERSION: u32 = 49;
    pub const DRIVER_MODEL_FOR_RENDER: u32 = 56;
    pub const DESCRIPTION: u32 = 66;
    pub const USER_DRIVER_VERSION: u32 = 18;

    pub fn parse(message: &'a [u8]) -> Result<Self, Malformed> {
        let size = declared_size(message, HEADER_SIZE + 4)?;
        Ok(Self { kind: u32_at(message, HEADER_SIZE)?, size, data: clamped(message, HEADER_SIZE + 8, size) })
    }
}

/// What's on the screen, for the current display mode query. Desktop Duplication asks this of the
/// adapter that renders the screen, and a refusal there is an invalid-argument error to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    /// In Windows' own format numbers, as the desktop has it.
    pub format: u32,
    pub refresh_millihertz: u32,
}

impl DisplayMode {
    /// Windows' format numbers for an ordinary desktop and an HDR one.
    pub const FORMAT_8_BIT: u32 = 21;
    pub const FORMAT_16_BIT_FLOAT: u32 = 113;
    /// The source, size, format, two rates, scan order, rotation, fixed output and flags.
    pub const ANSWER_SIZE: usize = 11 * size_of::<u32>();
    const PROGRESSIVE: u32 = 1;
    const NOT_ROTATED: u32 = 1;
    const MILLIHERTZ: u32 = 1000;

    /// Writes the answer for the source the guest asked about.
    pub fn answer(&self, source: u32, out: &mut Vec<u8>) {
        let rate = self.refresh_millihertz;
        for word in [
            source,
            self.width,
            self.height,
            self.format,
            rate.div_ceil(Self::MILLIHERTZ),
            rate,
            Self::MILLIHERTZ,
            Self::PROGRESSIVE,
            Self::NOT_ROTATED,
            0,
            0,
        ] {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
}

/// The driver model as adapter queries spell it.
pub const DRIVER_MODEL_NUMBER: u32 = 3000;

/// The WDDM version an older guest is told, in the caps' spelling (0x2700) and the adapter
/// queries' (2700): 2.7, the newest Windows 10 knows. It refuses an adapter that claims WDDM 3.0.
pub const OLDER_DRIVER_MODEL_CAPS: u32 = 0x2700;

/// A WDDM version in the caps' spelling, as adapter queries spell it: 0x2700 is 2700.
pub fn driver_model_number(caps: u32) -> u32 {
    let digits = format!("{caps:x}");
    digits.parse().unwrap_or(DRIVER_MODEL_NUMBER)
}

/// The card's PCI identity. The subsystem fields repeat the card's own numbers.
pub fn physical_adapter_ids(vendor: u16, device: u16, revision: u8, out: &mut Vec<u8>) {
    let (vendor, device) = (u32::from(vendor), u32::from(device));
    for field in [0, vendor, device, vendor, device, u32::from(revision), 0] {
        put_u32(out, field);
    }
}

/// The flip queue answer's size: hardware queue length, software queue length and flags.
pub const FLIP_QUEUE_ANSWER_SIZE: usize = 3 * size_of::<u32>();
/// The longest software flip queue Windows allows.
const SOFTWARE_FLIP_QUEUE: u32 = 31;

/// What Windows answers for an adapter whose caps claim no flip features, as the caps above don't.
/// Direct3D 9 refuses the adapter without it.
pub fn flip_queue(out: &mut Vec<u8>) {
    for field in [0, SOFTWARE_FLIP_QUEUE, 0] {
        put_u32(out, field);
    }
}

pub fn segment_sizes(dedicated: u64, shared: u64, out: &mut Vec<u8>) {
    put_u64(out, dedicated);
    put_u64(out, 0);
    put_u64(out, shared);
}

/// The adapter's name, as UTF-16 padded to the size of the guest's buffer.
pub fn description_answer(description: &str, size: usize, out: &mut Vec<u8>) {
    let start = out.len();
    for unit in description.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    pad_to(out, start + size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_mode_says_its_size_and_rate() {
        let mode = DisplayMode { width: 2560, height: 1440, format: 21, refresh_millihertz: 143_856 };
        let mut out = Vec::new();
        mode.answer(2, &mut out);
        assert_eq!(out.len(), DisplayMode::ANSWER_SIZE);
        let words: Vec<u32> =
            out.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        assert_eq!(words, [2, 2560, 1440, 21, 144, 143_856, 1000, 1, 1, 0, 0]);
    }

    #[test]
    fn open_adapter_repeats_the_oldest_version() {
        let mut message = vec![0; HEADER_SIZE + 8];
        message[HEADER_SIZE + 4] = 7;
        let mut out = Vec::new();
        open_adapter(&message, &mut out).unwrap();
        assert_eq!(out.len(), 16);
        assert_eq!(u32_at(&out, 8), Ok(INTERFACE_VERSION));
        assert_eq!(u32_at(&out, 12), Ok(7));
    }

    #[test]
    fn an_older_guest_gets_its_own_version_back() {
        let mut message = vec![0; HEADER_SIZE + 8];
        message[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&27u32.to_le_bytes());
        message[HEADER_SIZE + 4] = 16;
        let mut out = Vec::new();
        assert_eq!(open_adapter(&message, &mut out), Ok(27));
        assert_eq!(u32_at(&out, 8), Ok(27));
        assert_eq!(u32_at(&out, 12), Ok(16));
    }

    #[test]
    fn a_newer_guest_gets_this_hosts_version() {
        let offer = Offer { version: 45, last_compatible: 16 };
        assert_eq!(offer.agreed(), INTERFACE_VERSION);
    }

    #[test]
    fn a_wddm_version_spells_the_same_in_both_places() {
        assert_eq!(driver_model_number(0x2700), 2700);
        assert_eq!(driver_model_number(DRIVER_MODEL_CAPS), DRIVER_MODEL_NUMBER);
    }

    #[test]
    fn an_older_guest_is_told_of_no_flag_it_doesnt_know() {
        let both = ASYNC_MESSAGES | KEEP_CPU_VIEWS;
        assert_eq!(flags_for_version(both, 40), both);
        assert_eq!(flags_for_version(both, 0x21), KEEP_CPU_VIEWS);
        assert_eq!(flags_for_version(both, 27), 0);
    }

    #[test]
    fn the_identity_answer_size_is_the_whole_answer() {
        let mut out = Vec::new();
        let answer = IdentityAnswer { description: "Card", vendor: 1, device: 2, flags: 0 };
        adapter_identity(&answer, &mut out);
        assert_eq!(out.len(), IDENTITY_ANSWER_SIZE);
    }

    #[test]
    fn the_offer_gives_the_guests_own_adapter_id() {
        let mut message = vec![0; HEADER_SIZE + 16];
        message[HEADER_SIZE + 8..].copy_from_slice(&0x6949u64.to_le_bytes());
        assert_eq!(guest_adapter_id(&message), Some(0x6949));
        assert_eq!(guest_adapter_id(&message[..HEADER_SIZE + 8]), None);
    }

    #[test]
    fn identity_has_fixed_text_fields() {
        let mut out = Vec::new();
        let answer = IdentityAnswer { description: "Card", vendor: 0x1234, device: 0xABCD, flags: 0 };
        adapter_identity(&answer, &mut out);
        assert_eq!(out.len(), 16 + 8 + 160 + 520 + 8);
        let id = crate::wire::utf16_until_zero(&out[184..]);
        assert_eq!(id, "PCI\\VEN_1234&DEV_ABCD");
    }

    #[test]
    fn the_flip_queue_is_software_only() {
        let mut out = Vec::new();
        flip_queue(&mut out);
        assert_eq!(out.len(), FLIP_QUEUE_ANSWER_SIZE);
        assert_eq!((u32_at(&out, 0), u32_at(&out, 4), u32_at(&out, 8)), (Ok(0), Ok(31), Ok(0)));
    }

    #[test]
    fn caps_need_room_for_their_fields() {
        let query = CapsQuery { kind: CapsQuery::GENERAL, out_size: 0x10 };
        assert_eq!(driver_caps(query, 8, &mut Vec::new()), Err(Malformed));
    }

    #[test]
    fn the_memory_manager_takes_cross_adapter_allocations() {
        let mut out = Vec::new();
        driver_caps(CapsQuery { kind: CapsQuery::GENERAL, out_size: 0x154 }, 8, &mut out).unwrap();
        let caps = u32_at(&out, CAPS_MEMORY_MANAGER);
        assert_eq!(caps.map(|caps| caps & MEMORY_CROSS_ADAPTER), Ok(MEMORY_CROSS_ADAPTER));
    }

    #[test]
    fn unknown_caps_are_zeros_of_the_size_asked() {
        let mut out = Vec::new();
        driver_caps(CapsQuery { kind: 99, out_size: 12 }, 8, &mut out).unwrap();
        assert_eq!(out, [0; 12]);
    }

    #[test]
    fn node_zero_draws_and_the_rest_copy() {
        let (mut first, mut second) = (Vec::new(), Vec::new());
        node_description(0, &mut first);
        node_description(4, &mut second);
        assert_eq!(first.len(), NODE_ANSWER_SIZE);
        assert_eq!(u32_at(&first, 0), Ok(ENGINE_3D));
        assert_eq!(u32_at(&second, 0), Ok(ENGINE_COPY));
        assert_eq!(crate::wire::utf16_until_zero(&second[NODE_NAME..]), "Copy");
        assert_eq!(second[NODE_GPU_PAGING], 1);
    }
}
