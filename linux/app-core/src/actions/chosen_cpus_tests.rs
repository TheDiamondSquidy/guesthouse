//! CPUs the user chose keep a machine there, whole cores at a time, unless it uses the entire CPU.

use super::tests::{machine, plain_task_context};
use super::{Boot, plan_for};
use crate::cpu_placement::Placement;
use crate::machine::Machine;
use crate::testing::Scratch;

/// Four cores of two threads, the second threads last: CPU n and n + 4 share a core.
fn smt_pc(scratch: &Scratch, context: &mut crate::context::Context) {
    for cpu in 0..8u32 {
        let (first, second) = (cpu % 4, cpu % 4 + 4);
        scratch.write(&format!("smtcpus/cpu{cpu}/topology/core_cpus_list"), format!("{first},{second}\n"));
        scratch
            .write(&format!("smtcpus/cpu{cpu}/topology/thread_siblings_list"), format!("{first},{second}\n"));
    }
    context.cpus = scratch.path("smtcpus");
}

#[test]
fn chosen_cpus_pin_the_machine_with_their_hyperthreads() {
    let scratch = Scratch::new();
    let mut context = plain_task_context(&scratch);
    smt_pc(&scratch, &mut context);
    let chosen = Machine { pin_cpus: "0-1".to_owned(), cores: 2, ..machine(&context) };
    let plan = plan_for(&context, &chosen, Boot::Gpu);
    // Each vCPU gets a core of the chosen ones, and the core's second thread stays idle rather than
    // going to the host: CPU 4 and 5 are 0's and 1's siblings. QEMU's own threads go to the rest.
    assert_eq!(plan.vcpu_pins, vec![0, 1]);
    let rest = crate::pin_cores::parse_list(&plan.pin.expect("pinned to the chosen CPUs"));
    assert_eq!(rest, vec![2, 3, 6, 7]);
}

#[test]
fn a_chosen_cpu_never_leaves_its_sibling_to_the_host() {
    let scratch = Scratch::new();
    let mut context = plain_task_context(&scratch);
    smt_pc(&scratch, &mut context);
    // Four vCPUs on "0-1": both threads of both cores, as the guest's two-thread cores.
    let chosen = Machine { pin_cpus: "0-1".to_owned(), cores: 4, ..machine(&context) };
    assert_eq!(chosen.chosen_set(&context.cpus), vec![0, 1, 4, 5]);
    let plan = plan_for(&context, &chosen, Boot::Gpu);
    assert!(plan.vcpu_pins.iter().all(|cpu| [0, 1, 4, 5].contains(cpu)), "{:?}", plan.vcpu_pins);
}

#[test]
fn emulator_cpus_say_where_qemus_own_threads_go() {
    let scratch = Scratch::new();
    let mut context = plain_task_context(&scratch);
    smt_pc(&scratch, &mut context);
    let chosen = Machine {
        pin_cpus: "0-1".to_owned(),
        emulator_cpus: "6,7".to_owned(),
        cores: 2,
        ..machine(&context)
    };
    let plan = plan_for(&context, &chosen, Boot::Gpu);
    assert_eq!(plan.vcpu_pins, vec![0, 1]);
    assert_eq!(plan.pin.as_deref(), Some("6-7"));
    let own = plan_for(&context, &Machine { emulator_cpus: String::new(), ..chosen }, Boot::Gpu);
    assert_eq!(own.pin.as_deref(), Some("2-3,6-7"), "the app's choice without them");
}

#[test]
fn the_entire_cpu_setting_leaves_the_chosen_cpus_saved_but_unused() {
    let scratch = Scratch::new();
    let mut context = plain_task_context(&scratch);
    smt_pc(&scratch, &mut context);
    let machine = Machine {
        pin_cpus: "0-1".to_owned(),
        cores: 2,
        cpu_placement: Placement { entire_cpu: true, automatic: false },
        ..machine(&context)
    };
    let plan = plan_for(&context, &machine, Boot::Gpu);
    assert_eq!(plan.pin, None);
    assert_eq!(machine.pin_cpus, "0-1");
}

#[test]
fn no_chosen_cpus_and_no_pinning_leaves_the_machine_on_every_cpu() {
    let scratch = Scratch::new();
    let mut context = plain_task_context(&scratch);
    smt_pc(&scratch, &mut context);
    let plan = plan_for(&context, &Machine { vcache_pin: false, ..machine(&context) }, Boot::Gpu);
    assert_eq!(plan.pin, None);
}
