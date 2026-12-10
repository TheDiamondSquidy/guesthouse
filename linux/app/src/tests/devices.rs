//! The Devices area's model tests: feed its `UiAction`s to `super::app_with`, look at
//! `view_model::build`. `display.rs` is the pattern.

use super::{act, app_with, machines, run_jobs};
use crate::actions::devices::facts::{DevicesFacts, RecipeFacts};
use crate::app::{App, Message};
use guesthouse_app_core::machine::{Machine, load};
use guesthouse_app_core::settings::{CARD_MEMORY_FIELD, write_setup};
use guesthouse_app_core::tasks::State;
use guesthouse_app_core::testing::{Scratch, scratch_context};
use guesthouse_ui::areas::devices::{
    CardVm, DevicesAction, DevicesArea, DevicesField, DevicesRow, DevicesStepper, DevicesSwitch, EntryRowVm,
    NoteVm, StepperVm,
};
use guesthouse_ui::{TabId, TextFieldId, UiAction};
use std::sync::Arc;

fn area(app: &App, n: usize) -> DevicesArea {
    crate::view_model::build(app).machines[n].areas.devices.clone()
}

fn devices(action: DevicesAction) -> UiAction {
    UiAction::Devices(action)
}

fn stepper(card: &CardVm<DevicesRow>, key: DevicesStepper) -> StepperVm {
    card.rows
        .iter()
        .find_map(|row| match row {
            DevicesRow::Stepper(vm) if vm.key == key => Some(vm.clone()),
            _ => None,
        })
        .expect("the stepper")
}

fn switch(card: &CardVm<DevicesRow>, key: DevicesSwitch) -> Option<(bool, bool)> {
    card.rows.iter().find_map(|row| match row {
        DevicesRow::Switch(vm) if vm.key == key => Some((vm.on, vm.can_edit)),
        _ => None,
    })
}

fn note(card: &CardVm<DevicesRow>, id: &str) -> Option<NoteVm<DevicesAction>> {
    card.rows.iter().find_map(|row| match row {
        DevicesRow::Note(vm) if vm.id == id => Some(vm.clone()),
        _ => None,
    })
}

#[test]
fn cores_and_ram_wait_for_what_this_pc_allows_then_step_within_it() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let figures = area(&app, 0).processor.unwrap();
    assert_eq!(figures.title, "Processor and Memory");
    let cores = stepper(&figures, DevicesStepper::Cores);
    assert!(!cores.can_less && !cores.can_more, "nothing to step within until the facts are read");
    let cores_now = app.entry("w11").unwrap().machine.cores;
    let mut facts = DevicesFacts::unknown("w11");
    facts.most_cores = cores_now + 1;
    app.areas.devices.facts = Some(facts);
    let cores = stepper(&area(&app, 0).processor.unwrap(), DevicesStepper::Cores);
    assert!(cores.can_less && cores.can_more);
    assert_eq!(cores.subtitle, "This PC has 16");
    act(&mut app, devices(DevicesAction::Step(DevicesStepper::Cores, 1)));
    run_jobs(&mut app);
    assert_eq!(load(&app.context, "w11").unwrap().cores, cores_now + 1);
    // At the top, a step more does nothing.
    act(&mut app, devices(DevicesAction::Step(DevicesStepper::Cores, 1)));
    assert!(app.jobs.whats().is_empty());
    act(&mut app, devices(DevicesAction::Step(DevicesStepper::Ram, -1)));
    run_jobs(&mut app);
    assert_eq!(load(&app.context, "w11").unwrap().ram_gib, machines(&scratch)[0].ram_gib - 1);
}

#[test]
fn a_running_machine_s_figures_cannot_change_and_say_so() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    app.areas.devices.facts = Some(DevicesFacts::unknown("w11"));
    app.entry_mut("w11").unwrap().status.state = State::Running;
    let figures = area(&app, 0).processor.unwrap();
    assert_eq!(figures.note, "The VM must be off to change these.");
    let ram = stepper(&figures, DevicesStepper::Ram);
    assert!(!ram.can_less && !ram.can_more);
    let sound = area(&app, 0).sound.unwrap();
    assert_eq!(switch(&sound, DevicesSwitch::Sound).map(|(_, edit)| edit), Some(false));
    act(&mut app, devices(DevicesAction::Step(DevicesStepper::Ram, -1)));
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::Sound)));
    assert!(app.jobs.whats().is_empty(), "nothing is saved while it runs");
    // Starting with the PC can change whenever.
    let startup = area(&app, 0).startup.unwrap();
    assert_eq!(switch(&startup, DevicesSwitch::StartWithPc).map(|(_, edit)| edit), Some(true));
}

#[test]
fn the_switches_save_and_only_a_gpu_machine_has_sound() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    assert!(area(&app, 1).sound.is_none(), "Ubuntu has none");
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::StartWithPc)));
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::NoJail)));
    run_jobs(&mut app);
    let machine = load(&app.context, "w11").unwrap();
    assert!(machine.start_with_pc);
    assert!(machine.start_without_jail);
    let processor = area(&app, 0).processor.unwrap();
    assert!(!switch(&processor, DevicesSwitch::VcachePin).unwrap().1, "no V-Cache cores were found");
    let video_memory = area(&app, 0).video_memory.unwrap();
    assert_eq!(stepper(&video_memory, DevicesStepper::Vram).subtitle, "In GiB, 0 for none");
    assert!(area(&app, 1).video_memory.is_none(), "only Windows has a cap");
}

#[test]
fn the_account_row_names_the_password_file_and_copies_its_path() {
    let scratch = Scratch::new();
    let app = app_with(&scratch, machines(&scratch));
    let account = note(&area(&app, 0).guest.unwrap(), "account").unwrap();
    let file = app.entry("w11").unwrap().machine.password_file(&app.context);
    assert!(account.subtitle.ends_with(&format!("with its password in {}", file.display())));
    assert_eq!(account.buttons[0].action, DevicesAction::Copy(file.display().to_string()));
}

#[test]
fn run_again_needs_a_machine_that_runs() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let mut facts = DevicesFacts::unknown("w11");
    facts.recipe =
        Some(RecipeFacts { name: "Steam".into(), said: "From the shelf".into(), runs: "steam".into() });
    app.areas.devices.facts = Some(facts);
    let guest = area(&app, 0).guest.unwrap();
    assert!(!note(&guest, "recipe").unwrap().buttons[1].enabled);
    assert_eq!(guest.note, "The machine has to be running: the steps run in the guest.");
    act(&mut app, devices(DevicesAction::RunRecipeAgain));
    assert!(app.jobs.whats().is_empty());
    app.entry_mut("w11").unwrap().status.state = State::Running;
    act(&mut app, devices(DevicesAction::RunRecipeAgain));
    assert_eq!(app.jobs.whats(), ["recipe w11", "look"]);
}

#[test]
fn remove_asks_in_its_card_and_then_the_machine_leaves_the_library() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    act(&mut app, UiAction::SelectTab(TabId::Advanced));
    app.update(Message::Tick);
    assert!(app.jobs.whats().contains(&"devices facts w11".to_owned()), "{:?}", app.jobs.whats());
    run_jobs(&mut app);
    let card = area(&app, 0).machine.expect("the Machine card once the facts are read");
    // The test's disks are outside the machines' folders: only the entry can go.
    assert_eq!(note(&card, "remove").unwrap().title, "Remove From Library");
    act(&mut app, devices(DevicesAction::Remove));
    let card = area(&app, 0).machine.unwrap();
    assert!(card.rows.iter().any(|row| matches!(row, DevicesRow::Question(_))));
    act(&mut app, devices(DevicesAction::Answer(false)));
    assert!(area(&app, 0).machine.unwrap().rows.len() == 1);
    act(&mut app, devices(DevicesAction::Remove));
    act(&mut app, devices(DevicesAction::Answer(true)));
    // The look the tick ran also has the Storage area read the shown machine's disk.
    assert!(app.jobs.whats().contains(&"remove w11".to_owned()), "{:?}", app.jobs.whats());
    run_jobs(&mut app);
    assert!(app.entry("w11").is_none());
    assert!(load(&app.context, "w11").is_err());
}

#[test]
fn the_menu_s_delete_asks_in_the_machine_card_on_advanced() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    act(&mut app, UiAction::SelectTab(TabId::Network));
    act(&mut app, UiAction::ToggleMoreMenu);
    assert!(crate::view_model::build(&app).machines[0].can_delete);
    let model = act(&mut app, UiAction::AskDeleteMachine("w11".into()));
    assert!(model.active_tab == TabId::Advanced && !model.more_menu_open);
    // Asked once the machine's facts are read, and the page scrolled to the card.
    app.update(Message::Tick);
    run_jobs(&mut app);
    let card = area(&app, 0).machine.unwrap();
    assert!(card.rows.iter().any(|row| matches!(row, DevicesRow::Question(_))));
    assert_eq!(crate::view_model::build(&app).page_to_end, 1);
}

/// A device in a scratch `/sys/bus/usb/devices`, with one interface of `class`.
fn plug(root: &std::path::Path, name: &str, (bus, address): (u32, u32), product: &str, class: &str) {
    let folder = root.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    for (field, value) in [
        ("busnum", bus.to_string()),
        ("devnum", address.to_string()),
        ("idVendor", "abcd".to_owned()),
        ("idProduct", "0001".to_owned()),
        ("product", product.to_owned()),
        ("bDeviceClass", "00".to_owned()),
    ] {
        std::fs::write(folder.join(field), value).unwrap();
    }
    let interface = root.join(format!("{name}:1.0"));
    std::fs::create_dir_all(&interface).unwrap();
    std::fs::write(interface.join("bInterfaceClass"), class).unwrap();
    std::fs::write(interface.join("bInterfaceProtocol"), "01").unwrap();
}

#[test]
fn usb_devices_are_read_on_the_devices_tab_and_attach_needs_a_running_machine() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let mut context = (*app.context).clone();
    context.usb_devices = scratch.path("usb");
    context.usb_nodes = scratch.path("nodes");
    plug(&context.usb_devices, "1-1", (1, 2), "Gadget", "ff");
    plug(&context.usb_devices, "1-2", (1, 3), "Keyboard", "03");
    app.context = std::sync::Arc::new(context);
    act(&mut app, UiAction::SelectTab(TabId::Hardware));
    app.update(Message::Tick);
    assert!(app.jobs.whats().contains(&"usb devices w11".to_owned()), "{:?}", app.jobs.whats());
    run_jobs(&mut app);
    let card = area(&app, 0).usb.unwrap();
    assert_eq!(card.note, "The VM must be running to attach one");
    let gadget = note(&card, "usb-usb-1-2").unwrap();
    assert_eq!(gadget.title, "Gadget");
    assert_eq!(gadget.subtitle, "abcd:0001");
    assert!(!gadget.buttons[0].enabled, "off, nothing can be attached");
    let keyboard = note(&card, "usb-usb-1-3").unwrap();
    assert_eq!(keyboard.subtitle, "abcd:0001. This PC is using it: keyboard");
    // Running, a device this user can't open asks for the step as root, in the card.
    app.entry_mut("w11").unwrap().status.state = State::Running;
    act(&mut app, devices(DevicesAction::AttachUsb("usb-1-2".into())));
    let question = area(&app, 0).usb.unwrap().rows.into_iter().find_map(|row| match row {
        DevicesRow::Question(vm) => Some(vm),
        _ => None,
    });
    let question = question.expect("the step as root");
    assert_eq!(question.title, "One Step Needs Root");
    // It is the page's last row, so the page goes to it (issue 872: it landed under the window).
    assert_eq!(crate::view_model::build(&app).page_to_end, 1);
    assert!(question.block.unwrap().contains("udevadm"));
    assert!(question.confirm.is_none());
    act(&mut app, devices(DevicesAction::Answer(false)));
    assert!(area(&app, 0).usb.unwrap().rows.iter().all(|row| !matches!(row, DevicesRow::Question(_))));
}

#[test]
fn the_apps_tab_follows_the_switch_and_the_machine() {
    use guesthouse_app_core::app_windows::page;
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    assert!(area(&app, 1).apps.is_none(), "only a Windows machine has app windows");
    act(&mut app, UiAction::SelectTab(TabId::Apps));
    let apps = area(&app, 0).apps.unwrap();
    assert!(!apps.switch.can_edit, "the switch waits for its file to be read");
    app.update(Message::Tick);
    assert!(app.jobs.whats().contains(&"apps w11".to_owned()), "{:?}", app.jobs.whats());
    run_jobs(&mut app);
    let apps = area(&app, 0).apps.unwrap();
    assert!(!apps.switch.on && apps.switch.can_edit);
    assert_eq!(apps.message.as_deref(), Some(page::SWITCH_OFF_BODY));
    assert_eq!(apps.count, None);
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::AppWindows)));
    assert!(!area(&app, 0).apps.unwrap().switch.can_edit, "greyed while it is written");
    run_jobs(&mut app);
    app.update(Message::Tick);
    run_jobs(&mut app);
    let apps = area(&app, 0).apps.unwrap();
    assert!(apps.switch.on);
    assert_eq!(apps.heading, page::HEADING_LAUNCHER);
    assert_eq!(apps.message, Some(page::off_and_none("Windows 11")));
    assert_eq!(apps.count, Some(page::launcher_count_text(0)));
    // Running, the guest is asked; with no guest there, the page says why and offers Try Again.
    app.entry_mut("w11").unwrap().status.state = State::Running;
    app.update(Message::Tick);
    run_jobs(&mut app);
    let apps = area(&app, 0).apps.unwrap();
    assert_eq!(apps.heading, page::HEADING_FOUND);
    assert!(apps.try_again, "{:?}", apps.message);
    // As the GTK page, a problem goes to the log once.
    assert_eq!(app.jobs.whats(), ["log apps page"]);
    act(&mut app, devices(DevicesAction::LookAtApps));
    assert!(area(&app, 0).apps.unwrap().looking);
}

#[test]
fn a_program_s_icon_from_the_launcher_shows_and_one_with_none_has_the_letter() {
    use crate::actions::devices::apps::solid_png;
    use guesthouse_app_core::app_windows::Launch;
    use guesthouse_app_core::app_windows::launcher::{self, Program};
    use guesthouse_app_core::app_windows::set_on;
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let machine = app.entry("w11").unwrap().machine.clone();
    set_on(&app.context, &machine, true).unwrap();
    let program = |name: &str, icon: Option<Vec<u8>>| Program {
        name: name.into(),
        exe: format!("{name}.exe"),
        launch: Launch::App(format!("{name}.exe")),
        icon,
    };
    launcher::add(&app.context, &machine, &program("Steam", Some(solid_png(32, [9, 9, 9, 255])))).unwrap();
    launcher::add(&app.context, &machine, &program("Notepad", None)).unwrap();
    act(&mut app, UiAction::SelectTab(TabId::Apps));
    app.update(Message::Tick);
    run_jobs(&mut app);
    let apps = area(&app, 0).apps.unwrap();
    let icon = |name: &str| {
        apps.programs.iter().find(|row| row.name.starts_with(name)).map(|row| row.icon.is_some())
    };
    assert_eq!(icon("Steam"), Some(true), "{:?}", apps.programs);
    assert_eq!(icon("Notepad"), Some(false));
}

fn entry_of(card: &CardVm<DevicesRow>, key: DevicesField) -> EntryRowVm {
    card.rows
        .iter()
        .find_map(|row| match row {
            DevicesRow::Entry(vm) if vm.key == key => Some(vm.clone()),
            _ => None,
        })
        .expect("the entry")
}

/// An app whose PC has 8 CPUs, CPU n and n + 4 being the two threads of one core.
fn app_on_eight_cpus(scratch: &Scratch, machines: Vec<Machine>) -> App {
    let mut context = scratch_context(scratch);
    context.cpus = scratch.path("cpus");
    for cpu in 0..8 {
        scratch.write(&format!("cpus/cpu{cpu}/topology/core_id"), format!("{}\n", cpu % 4));
        scratch.write(&format!("cpus/cpu{cpu}/topology/physical_package_id"), "0\n");
        scratch.write(
            &format!("cpus/cpu{cpu}/topology/thread_siblings_list"),
            format!("{},{}\n", cpu % 4, cpu % 4 + 4),
        );
    }
    let context = Arc::new(context);
    for machine in &machines {
        std::fs::create_dir_all(machine.folder(&context)).unwrap();
        machine.save(&context).unwrap();
    }
    App::for_tests(context, machines)
}

fn type_into(app: &mut App, field: DevicesField, value: &str) {
    act(app, UiAction::TextChanged { field: TextFieldId::Devices(field), value: value.to_owned() });
}

#[test]
fn chosen_cpus_are_saved_with_each_cores_other_thread_and_only_while_the_machine_is_off() {
    let scratch = Scratch::new();
    let mut app = app_on_eight_cpus(&scratch, machines(&scratch));
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::PinCpus);
    assert!(row.entry.value.is_empty() && !row.entry.changed() && row.can_edit);
    type_into(&mut app, DevicesField::PinCpus, "2,0");
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::PinCpus);
    assert_eq!(row.entry.value, "2,0");
    assert!(row.entry.changed(), "typed, not saved: Apply shows");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::PinCpus)));
    run_jobs(&mut app);
    assert_eq!(load(&app.context, "w11").unwrap().pin_cpus, "0,2,4,6", "taskset's way, with the siblings");
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::PinCpus);
    assert_eq!(row.entry.value, "0,2,4,6");
    assert!(!row.entry.changed());
    // Cleared, it lets the VM run anywhere.
    type_into(&mut app, DevicesField::PinCpus, "");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::PinCpus)));
    run_jobs(&mut app);
    assert_eq!(load(&app.context, "w11").unwrap().pin_cpus, "");
    // A running machine's CPUs are not changed.
    app.entry_mut("w11").unwrap().status.state = State::Running;
    type_into(&mut app, DevicesField::PinCpus, "1");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::PinCpus)));
    assert!(app.jobs.whats().is_empty());
}

#[test]
fn a_cpu_list_that_cannot_be_read_or_names_a_cpu_this_pc_lacks_is_refused_under_its_row() {
    let scratch = Scratch::new();
    let mut app = app_on_eight_cpus(&scratch, machines(&scratch));
    type_into(&mut app, DevicesField::EmulatorCpus, "3,9");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::EmulatorCpus)));
    assert!(app.jobs.whats().is_empty(), "nothing is saved");
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::EmulatorCpus);
    assert_eq!(row.error.as_deref(), Some("This PC has no CPU 9."));
    assert_eq!(row.entry.value, "3,9", "what was typed stays to be corrected");
    type_into(&mut app, DevicesField::EmulatorCpus, "3,x");
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::EmulatorCpus);
    assert_eq!(row.error, None, "typing takes the complaint away");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::EmulatorCpus)));
    let row = entry_of(&area(&app, 0).processor.unwrap(), DevicesField::EmulatorCpus);
    assert!(row.error.unwrap().contains("\"x\""), "the unreadable part is named");
    type_into(&mut app, DevicesField::EmulatorCpus, "6-7");
    act(&mut app, devices(DevicesAction::Apply(DevicesField::EmulatorCpus)));
    run_jobs(&mut app);
    assert_eq!(load(&app.context, "w11").unwrap().emulator_cpus, "6-7", "no siblings added here");
}

#[test]
fn each_vcpu_and_the_host_cpu_match_switch_for_a_machine_that_is_off_and_the_latter_is_windows_only() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let processor = area(&app, 0).processor.unwrap();
    assert_eq!(switch(&processor, DevicesSwitch::PinVcpus), Some((false, true)));
    assert_eq!(switch(&processor, DevicesSwitch::CpuTuning), Some((false, true)));
    assert!(switch(&area(&app, 1).processor.unwrap(), DevicesSwitch::CpuTuning).is_none());
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::PinVcpus)));
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::CpuTuning)));
    run_jobs(&mut app);
    let machine = load(&app.context, "w11").unwrap();
    assert!(machine.pin_vcpus && machine.cpu_tuning);
    app.entry_mut("w11").unwrap().status.state = State::Running;
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::PinVcpus)));
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::CpuTuning)));
    assert!(app.jobs.whats().is_empty());
    assert_eq!(switch(&area(&app, 0).processor.unwrap(), DevicesSwitch::PinVcpus), Some((true, false)));
}

#[test]
fn the_whole_card_lifts_the_cap_s_top_and_turning_it_off_brings_a_cap_above_the_host_s_share_down() {
    let scratch = Scratch::new();
    let mut app = app_with(&scratch, machines(&scratch));
    let card = serde_json::json!({ CARD_MEMORY_FIELD: 8 * 1024 });
    write_setup(&app.context, card.as_object().unwrap().clone()).unwrap();
    let video = area(&app, 0).video_memory.unwrap();
    assert_eq!(switch(&video, DevicesSwitch::WholeCard), Some((false, true)));
    assert!(area(&app, 1).video_memory.is_none(), "only Windows has a cap");
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::WholeCard)));
    run_jobs(&mut app);
    assert!(load(&app.context, "w11").unwrap().vram_whole_card);
    // With it on the cap may be all 8 GiB.
    let mut machine = load(&app.context, "w11").unwrap();
    machine.vram_gib = 8;
    machine.save(&app.context).unwrap();
    app.entry_mut("w11").unwrap().machine = machine;
    act(&mut app, devices(DevicesAction::Toggle(DevicesSwitch::WholeCard)));
    run_jobs(&mut app);
    let machine = load(&app.context, "w11").unwrap();
    assert!(!machine.vram_whole_card);
    assert_eq!(machine.vram_gib, 6, "a cap past the 6 GiB the host leaves comes down to it");
}
