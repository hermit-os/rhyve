# rhyve-aarch64

![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue)

AArch64 hardware-virtualization backend for the [rhyve](../../README.md) hypervisor.

`rhyve-aarch64` is a `#![no_std]` library that implements
[`rhyve-core`](../rhyve-core)'s `VcpuBackend` trait on top of EL2. It also
contains `rhyve-shim`, a small binary that makes EL2 available to rhyve.

## How it works

rhyve is a Hermit application and runs in EL1. The guest runs in EL1 as well, but
behind stage 2 translation. Switching between them requires EL2:

```
EL2   world switch
        ↑ hvc / trap / interrupt      ↓ eret
EL1   rhyve + Hermit (host)     |     guest (behind stage 2)
```

In contrast to x86, a kernel cannot enable virtualization on its own, and the
Hermit loader drops from EL2 to EL1 without leaving anything behind to get back.
Therefore, EL2 is taken over in two steps:

1. `rhyve-shim` boots in EL2 ahead of the unmodified loader. It initializes EL2,
   installs exception vectors and starts the loader, which does not touch them.
2. `init()` uses a hypercall of the shim to replace the vectors by the world
   switch of this crate and enables the MMU of EL2. The shim is not used anymore.

Hypercalls that are unknown to EL2, such as PSCI, are forwarded to the firmware.

| File                | Content                                                       |
|---------------------|---------------------------------------------------------------|
| `src/bin/shim.s`    | The shim                                                      |
| `src/switch.s`      | Code in EL2: world switch and services for the host           |
| `src/hvc.rs`        | Hypercall interface between EL1 and EL2                       |
| `src/context.rs`    | Register state shared with the world switch                   |
| `src/el2.rs`        | Takeover of EL2                                               |
| `src/stage2.rs`     | Stage 2 tables and VMIDs                                      |
| `src/vcpu.rs`       | vCPU, virtual timer and decoding of the exits                 |
| `src/vgic.rs`       | Emulated GICv3 distributor and redistributor                  |
| `src/sysreg.rs`     | Trapped system registers and features hidden from the guest   |
| `src/boot.rs`       | Page tables and registers the guest boots with                |

### Interrupts and timer

- Physical interrupts leave the guest, so that the host handles them. In addition,
  a time slice of 10 ms bounds each run, because the scheduler of the host is
  cooperative.
- The guest accesses the CPU interface of the GICv3 directly. Virtual interrupts
  are injected through the list registers.
- Host and guest share the virtual timer, which is switched on every entry and
  exit. While the guest runs, the EL2 physical timer covers the deadline of the
  host.

## Public API

- **`is_available()`**: checks whether the shim is present.
- **`init(gicr_base)`**: installs the world switch. `gicr_base` is the physical
  address of the GICv3 redistributors.
- **`Stage2`**: maps the guest-physical address space to a buffer of the host.
- **`init_guest_memory(guest_slice, kernel)`**: writes the boot page tables of the
  guest and synchronizes the caches for the loaded kernel.
- **`El2Cpu`**: the vCPU, which implements `VcpuBackend<GuestRegisters>`.
- **`timestamp()`** / **`timestamp_frequency()`**: the counter that the deadline of
  `ExitReason::Halt` refers to.
- **Constants** (`RAM_START`, `KERNEL_OFFSET`, `GICD_BASE`, …) describing the memory
  layout of the guest.

`rhyve_core::set_host_memory` has to be called before `init()`.

## Building the shim

```sh
cargo shim
```

The alias is defined in `.cargo/config.toml`. The binary is written to
`target/aarch64-unknown-none-softfloat/release/rhyve-shim`. The
[workspace README](../../README.md#aarch64) describes how to boot rhyve with it.

The shim is linked to `0x40200000` and expects the ELF image of the loader at
`0x40400000`, which matches the `virt` machine of QEMU.

## Tests

The unit tests cover the emulated GIC and the decoding of system registers. They
run on an AArch64 Linux host:

```sh
cargo test -p rhyve-aarch64 --lib --target aarch64-unknown-linux-gnu
```

## Limitations

- Tested only with QEMU's emulation (TCG), not on real hardware.
- One host core and one vCPU per guest.
- A GICv3 is required. The guest gets only private interrupts (SGIs and PPIs).
- SVE, SME, pointer authentication, memory tagging and the PMU are hidden from the
  guest.
- Guests must not mask the virtual timer in its interrupt handler, as Linux does.
- Guest-physical addresses are limited to 36 bits.

## Usage

`rhyve-aarch64` is part of the rhyve workspace and is consumed as a path
dependency; it is not published to crates.io.

## Licensing

Apache-2.0 OR MIT — see the [workspace README](../../README.md#licensing).
