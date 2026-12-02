use crate::keyboard;
use crate::vga::{Color, ColorCode, Vga};

const MAX_CMD_LEN: usize = 78;

/// Main shell loop — runs forever, processing keyboard input
pub fn run(screen: &mut Vga) -> ! {
    let mut cmd_buf: [u8; MAX_CMD_LEN] = [0; MAX_CMD_LEN];
    let mut cmd_len: usize = 0;

    let discarded = keyboard::discard_pending_startup_input();
    if discarded != 0 {
        crate::serial_write(b"[KBD] discarded queued startup input events=");
        crate::serial_dec(discarded as u64);
        crate::serial_write(b"\r\n");
    }
    print_prompt(screen);

    loop {
        crate::vcl::process::reap_zombies();
        if crate::graphics::virtio::take_fallback_request() {
            if !screen.activate_display_fallback() {
                crate::graphics::virtio::request_fallback();
            }
        }
        keyboard::poll();
        let event = keyboard::read_event();
        let navigation = event.and_then(|event| {
            if event.state != crate::vdba::ps2::KeyState::Pressed { return None; }
            match event.code {
                crate::vdba::ps2::KeyCode::PageUp => { screen.scrollback_page(-1); Some(true) }
                crate::vdba::ps2::KeyCode::PageDown => { screen.scrollback_page(1); Some(true) }
                crate::vdba::ps2::KeyCode::End => { screen.scrollback_page(0); Some(true) }
                _ => Some(false),
            }
        });
        let event_ascii = event.and_then(|event| {
            if event.state == crate::vdba::ps2::KeyState::Pressed
                && !matches!(event.code, crate::vdba::ps2::KeyCode::PageUp | crate::vdba::ps2::KeyCode::PageDown | crate::vdba::ps2::KeyCode::End) {
                event.ascii
            } else { None }
        });
        let input = if navigation == Some(true) { None } else { event_ascii.or_else(|| keyboard::read_key()) };

        if let Some(key) = input {
            match key {
                // Enter — execute command
                b'\n' => {
                    screen.write_string("\n");
                    if cmd_len > 0 {
                        execute_command(screen, &cmd_buf, cmd_len);
                    }
                    cmd_len = 0;
                    print_prompt(screen);
                }

                // Backspace
                0x08 => {
                    if cmd_len > 0 {
                        cmd_len -= 1;
                        // Move cursor back, overwrite with space, move back again
                        screen.write_byte(0x08);
                        screen.write_byte(b' ');
                        screen.write_byte(0x08);
                    }
                }

                // Tab — autocomplete (simple: just insert spaces for now)
                b'\t' => {
                    let spaces = 4 - (cmd_len % 4);
                    for _ in 0..spaces {
                        if cmd_len < MAX_CMD_LEN {
                            cmd_buf[cmd_len] = b' ';
                            cmd_len += 1;
                            screen.write_byte(b' ');
                        }
                    }
                }

                // Escape — clear current line
                0x1B => {
                    // Erase what was typed
                    for _ in 0..cmd_len {
                        screen.write_byte(0x08);
                        screen.write_byte(b' ');
                        screen.write_byte(0x08);
                    }
                    cmd_len = 0;
                }

                // Regular printable character
                ch if (0x20..=0x7E).contains(&ch) && cmd_len < MAX_CMD_LEN => {
                    cmd_buf[cmd_len] = ch;
                    cmd_len += 1;
                    screen.set_color(ColorCode::new(Color::White, Color::Black));
                    screen.write_byte(ch);
                }

                _ => {} // Ignore non-printable
            }
        } else {
            crate::atask::tick();
        }
    }
}

static mut SHELL_CWD: [u8; 128] = {
    let mut buf = [0u8; 128];
    buf[0] = b'/';
    buf
};
static mut SHELL_CWD_LEN: usize = 1;

pub fn get_cwd() -> &'static str {
    unsafe { core::str::from_utf8(&SHELL_CWD[..SHELL_CWD_LEN]).unwrap_or("/") }
}

pub fn set_cwd(path: &str) {
    let bytes = path.as_bytes();
    let len = bytes.len().min(127);
    unsafe {
        SHELL_CWD[..len].copy_from_slice(&bytes[..len]);
        SHELL_CWD_LEN = len;
    }
}

pub fn resolve_path_str<'a>(arg: &'a str, out: &'a mut [u8; 128]) -> &'a str {
    let trimmed = arg.trim();
    if trimmed.starts_with('/') {
        return trimmed;
    }
    if trimmed == "~" {
        return "/usrs/guest";
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let prefix = b"/usrs/guest/";
        let p_len = prefix.len();
        let r_bytes = rest.as_bytes();
        let total = p_len + r_bytes.len();
        if total <= 128 {
            out[..p_len].copy_from_slice(prefix);
            out[p_len..total].copy_from_slice(r_bytes);
            if let Ok(s) = core::str::from_utf8(&out[..total]) {
                return s;
            }
        }
        return "/usrs/guest";
    }

    let cwd = get_cwd();
    let cwd_bytes = cwd.as_bytes();
    let arg_bytes = trimmed.as_bytes();

    if cwd == "/" {
        let total = 1 + arg_bytes.len();
        if total <= 128 {
            out[0] = b'/';
            out[1..total].copy_from_slice(arg_bytes);
            if let Ok(s) = core::str::from_utf8(&out[..total]) {
                return s;
            }
        }
    } else {
        let total = cwd_bytes.len() + 1 + arg_bytes.len();
        if total <= 128 {
            out[..cwd_bytes.len()].copy_from_slice(cwd_bytes);
            out[cwd_bytes.len()] = b'/';
            out[cwd_bytes.len() + 1..total].copy_from_slice(arg_bytes);
            if let Ok(s) = core::str::from_utf8(&out[..total]) {
                return s;
            }
        }
    }
    trimmed
}

/// Print the shell prompt
fn print_prompt(screen: &mut Vga) {
    crate::serial_write(b"[SHELL] prompt ready\r\n");
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    screen.write_string("veyos");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string(":");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string(get_cwd());
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("> ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
}

/// Parse and execute a command
fn execute_command(screen: &mut Vga, buf: &[u8], len: usize) {
    // Extract command and args
    let input = &buf[..len];
    crate::serial_write(b"[SHELL] command: ");
    crate::serial_write(input);
    crate::serial_write(b"\r\n");

    // Find first space to split command and args
    let mut cmd_end = len;
    for (i, &b) in input.iter().enumerate().take(len) {
        if b == b' ' {
            cmd_end = i;
            break;
        }
    }

    let cmd = &input[..cmd_end];

    // Skip spaces after command to get args
    let mut args_start = cmd_end;
    while args_start < len && input[args_start] == b' ' {
        args_start += 1;
    }
    let args = if args_start < len {
        Some(&input[args_start..len])
    } else {
        None
    };

    // Match commands
    if bytes_eq(cmd, b"help") {
        cmd_help(screen);
    } else if bytes_eq(cmd, b"clear") || bytes_eq(cmd, b"cls") {
        cmd_clear(screen);
    } else if bytes_eq(cmd, b"about") {
        cmd_about(screen);
    } else if bytes_eq(cmd, b"echo") {
        cmd_echo(screen, args);
    } else if bytes_eq(cmd, b"moon") {
        cmd_moon(screen);
    } else if bytes_eq(cmd, b"reboot") {
        cmd_reboot();
    } else if bytes_eq(cmd, b"status") {
        cmd_status(screen);
    } else if bytes_eq(cmd, b"free") || bytes_eq(cmd, b"mem") {
        cmd_free(screen);
    } else if bytes_eq(cmd, b"cpu") {
        cmd_cpu(screen);
    } else if bytes_eq(cmd, b"cpuinfo") {
        cmd_cpuinfo(screen);
    } else if bytes_eq(cmd, b"schedstat") {
        cmd_schedstat(screen);
    } else if bytes_eq(cmd, b"smptest") {
        cmd_smptest(screen);
    } else if bytes_eq(cmd, b"sysinfo") {
        cmd_sysinfo(screen);
    } else if bytes_eq(cmd, b"devinfo") {
        cmd_devinfo(screen);
    } else if bytes_eq(cmd, b"usbports") || bytes_eq(cmd, b"usb") || bytes_eq(cmd, b"xhci") {
        let scan = args.map(|a| bytes_eq(a, b"scan")).unwrap_or(false);
        cmd_usbports(screen, scan);
    } else if bytes_eq(cmd, b"usbscan") || bytes_eq(cmd, b"scan") {
        cmd_usbports(screen, true);
    } else if bytes_eq(cmd, b"rst") {
        cmd_usb_reset(screen, args);
    } else if bytes_eq(cmd, b"kbd") || bytes_eq(cmd, b"kbdstat") {
        cmd_usb_keyboard(screen, args);
    } else if bytes_eq(cmd, b"gfxinfo") {
        cmd_gfxinfo(screen);
    } else if bytes_eq(cmd, b"dmesg") {
        cmd_dmesg(screen);
    } else if bytes_eq(cmd, b"color") {
        cmd_color(screen, args);
    } else if bytes_eq(cmd, b"cd") {
        cmd_cd(screen, args);
    } else if bytes_eq(cmd, b"pwd") {
        cmd_pwd(screen);
    } else if bytes_eq(cmd, b"ls") || bytes_eq(cmd, b"dir") {
        cmd_ls(screen, args);
    } else if bytes_eq(cmd, b"mkdir") {
        cmd_mkdir(screen, args);
    } else if bytes_eq(cmd, b"cat") || bytes_eq(cmd, b"type") {
        cmd_cat(screen, args);
    } else if bytes_eq(cmd, b"write") {
        cmd_write(screen, args);
    } else if bytes_eq(cmd, b"touch") {
        cmd_touch(screen, args);
    } else if bytes_eq(cmd, b"rm") || bytes_eq(cmd, b"del") {
        cmd_rm(screen, args);
    } else if bytes_eq(cmd, b"stat") {
        cmd_stat(screen, args);
    } else if bytes_eq(cmd, b"mount") {
        cmd_mount(screen);
    } else if bytes_eq(cmd, b"df") {
        cmd_df(screen);
    } else if bytes_eq(cmd, b"tree") {
        cmd_tree(screen, args);
    } else if bytes_eq(cmd, b"chmod") {
        cmd_chmod(screen, args);
    } else if bytes_eq(cmd, b"adrv") || bytes_eq(cmd, b"drv") {
        cmd_adrv(screen, args);
    } else if bytes_eq(cmd, b"atask") || bytes_eq(cmd, b"top") {
        crate::atask::run(screen);
    } else if bytes_eq(cmd, b"storage") || bytes_eq(cmd, b"sata") || bytes_eq(cmd, b"disk") {
        cmd_disk(screen);
    } else if bytes_eq(cmd, b"vdfs") {
        cmd_vdfs(screen, args);
    } else if bytes_eq(cmd, b"ps") {
        cmd_ps(screen);
    } else if bytes_eq(cmd, b"proc") {
        cmd_proc(screen, args);
    } else if bytes_eq(cmd, b"kill") {
        cmd_kill(screen, args);
    } else if bytes_eq(cmd, b"spawn") || bytes_eq(cmd, b"run") {
        cmd_spawn(screen, args);
    } else if bytes_eq(cmd, b"gfx") {
        crate::agfx::run_interactive();
        // After returning from graphics mode, screen state is restored
        screen.clear();
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("  Returned from AGfx graphics mode.\n");
    } else if bytes_eq(cmd, b"gfxrefresh") {
        cmd_gfxrefresh(screen);
    } else if bytes_eq(cmd, b"gfxirq") {
        cmd_gfxirq(screen, args);
    } else if bytes_eq(cmd, b"gfxbench") {
        match screen.gfx_benchmark() {
            Some((mean_us, min_us, max_us, full_us, dirty_bytes, full_bytes, buffered)) => {
                crate::serial_write(b"[G02-BENCH] mode=");
                crate::serial_write(if buffered { &b"GOP-RAM-shadow"[..] } else { &b"GOP-direct"[..] });
                crate::serial_write(b" dirty_bytes="); crate::serial_dec(dirty_bytes as u64);
                crate::serial_write(b" dirty_mean_us="); crate::serial_dec(mean_us);
                crate::serial_write(b" dirty_range_us="); crate::serial_dec(min_us);
                crate::serial_putb(b'-'); crate::serial_dec(max_us);
                crate::serial_write(b" full_bytes="); crate::serial_dec(full_bytes as u64);
                crate::serial_write(b" full_us="); crate::serial_dec(full_us);
                crate::serial_write(b" samples=5,1 clock=VDBA-now_us\r\n");
                screen.write_string("  Bounded framebuffer dirty/full repaint measured; see serial log.\n");
            }
            None => {
                crate::serial_write(b"[G02-BENCH] SKIP: no active software framebuffer\r\n");
                screen.write_string("  Benchmark unavailable: no active software framebuffer.\n");
            }
        }
    } else if bytes_eq(cmd, b"m18crash") {
        cmd_m18crash(screen);
    } else {
        // Unknown command
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Unknown command: ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        write_bytes(screen, cmd);
        screen.write_string("\n");
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("  Type 'help' for available commands.\n");
    }
}

fn cmd_help(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  VeyOS Shell Commands:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    let commands: &[(&str, &str)] = &[
        ("help", "Show this help message"),
        ("clear / cls", "Clear the screen"),
        ("about", "About VeyOS"),
        ("echo <text>", "Print text to screen"),
        ("moon", "Show the moon"),
        ("status", "Show system status overview"),
        ("free / mem", "Show RAM and heap memory usage"),
        ("cpu", "Show CPU & clocksource info"),
        ("cpuinfo", "Show ACPI and SMP CPU states"),
        ("schedstat", "Show per-CPU kernel-worker scheduler counters"),
        ("smptest", "Run bounded pinned SMP kernel-worker validation"),
        ("sysinfo", "Show OS uptime and system ticks"),
        ("devinfo", "Show VDBA registered devices"),
        ("cd <path>", "Change current directory"),
        ("pwd", "Print working directory"),
        ("ls / dir", "List directory contents"),
        ("mkdir <path>", "Create a new directory"),
        ("cat <path>", "Display file contents"),
        ("write <p> <t>", "Write text to file"),
        ("touch <path>", "Create an empty file"),
        ("rm <path>", "Remove a file or empty dir"),
        ("stat <path>", "Show object metadata / inode"),
        ("tree [path]", "Visual directory tree"),
        ("mount", "List active mount points"),
        ("df", "Show filesystem disk usage"),
        ("chmod <m> <p>", "Change file/dir permissions"),
        ("disk / storage", "Show disk & VDFS geometry"),
        ("vdfs", "VDFS filesystem manager"),
        ("usb / xhci", "Show raw xHCI ports"),
        ("scan", "Rescan xHCI ports"),
        ("rst <port>", "Reset one xHCI port"),
        ("kbd", "Init USB keyboard"),
        ("color <0-15>", "Change text color"),
        ("adrv", "Load/list .adrv drivers"),
        ("atask / top", "System monitor (btop-style)"),
        ("ps", "List active processes"),
        ("proc <pid>", "Inspect process details"),
        ("kill <pid>", "Terminate a process"),
        ("spawn <path>", "Launch executable binary"),
        ("gfx", "Graphics mode (320x200)"),
        ("gfxrefresh", "Poll VirtIO-GPU display configuration once"),
        (
            "gfxirq [on|poll]",
            "Show or select GPU MSI-X/polling completions",
        ),
        ("gfxbench", "Run bounded calibrated presentation benchmarks"),
        ("gfxinfo", "Show framebuffer mode, pitch and memory policy"),
        ("dmesg", "Show the bounded kernel log ring"),
        ("kbdstat", "Show initialized USB keyboard state"),
        ("usb scan", "Read xHCI port and enumeration state"),
        (
            "m18crash",
            "[diagnostic] stop after durable VDFS journal commit",
        ),
        (
            "m18crash",
            "[diagnostic] stop after durable VDFS journal commit",
        ),
        ("reboot", "Reboot the system"),
    ];

    for (cmd, desc) in commands {
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("  ");
        screen.write_string(cmd);
        // Padding
        let pad = 16usize.saturating_sub(cmd.len());
        for _ in 0..pad {
            screen.write_byte(b' ');
        }
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(desc);
        screen.write_string("\n");
    }
}

/// Diagnostic-only crash boundary used on fresh disposable M18 images.
/// The command deliberately leaves the filesystem mounted and does not
/// perform a clean unmount after the injected durable-commit boundary.
fn cmd_m18crash(screen: &mut Vga) {
    #[cfg(feature = "m18-vdfs-journal-test")]
    {
        let Some(drive) = crate::drivers::ahci::get_active_drive() else {
            screen.write_string("  M18 crash probe requires SATA.\n");
            return;
        };
        match crate::vdfs::Vdfs::mount(drive) {
            Ok(mut fs) => {
                let path = "/usrs/guest/m18-crash-probe.bin";
                let data = b"M18 durable commit replay probe v1\n";
                match fs.create_file_path(path) {
                    Ok(ino) => match fs.write_file(ino, data) {
                        Ok(()) => {
                            fs.dev.abort_after_durable_commit_for_test();
                            match fs.sync() {
                                Err(crate::vdfs::VdfsError::IoError(
                                    crate::block::BlockError::PowerLoss,
                                )) => {
                                    crate::serial_write(
                                        b"[M18] DURABLE_COMMIT_CRASH_POINT_REACHED\r\n",
                                    );
                                    screen.write_string("  Durable commit reached; external harness must terminate QEMU now.\n");
                                }
                                Err(_) => {
                                    crate::serial_write(b"[M18] CRASH_PROBE_FAILED sync error\r\n")
                                }
                                Ok(()) => crate::serial_write(
                                    b"[M18] CRASH_PROBE_FAILED hook not reached\r\n",
                                ),
                            }
                        }
                        Err(_) => crate::serial_write(b"[M18] CRASH_PROBE_FAILED write error\r\n"),
                    },
                    Err(_) => crate::serial_write(b"[M18] CRASH_PROBE_FAILED create error\r\n"),
                }
            }
            Err(_) => crate::serial_write(b"[M18] CRASH_PROBE_FAILED mount error\r\n"),
        }
    }
    #[cfg(not(feature = "m18-vdfs-journal-test"))]
    {
        let _ = screen;
        crate::serial_write(b"[M18] crash probe unavailable; build with m18-vdfs-journal-test\r\n");
    }
}

fn cmd_clear(screen: &mut Vga) {
    screen.clear();
}

fn cmd_gfxrefresh(screen: &mut Vga) {
    use crate::graphics::virtio::ConfigurationRefresh;
    match crate::graphics::virtio::refresh_configuration() {
        Ok(ConfigurationRefresh::NoEvent) => {
            screen.write_string("  Display unchanged (no device event).\n")
        }
        Ok(ConfigurationRefresh::Unchanged) => {
            screen.write_string("  Display configuration checked; mode unchanged.\n")
        }
        Ok(ConfigurationRefresh::Surface(surface)) => {
            if screen.activate_virtio(surface) {
                screen.write_string("  Display surface reconfigured and redrawn.\n");
            } else {
                screen.write_string("  Surface handoff failed; switching to fallback.\n");
                let _ = screen.activate_display_fallback();
            }
        }
        Ok(ConfigurationRefresh::Disabled) | Err(_) => {
            screen.write_string("  VirtIO-GPU unavailable; switching to display fallback.\n");
            let _ = screen.activate_display_fallback();
        }
    }
}

fn cmd_gfxirq(screen: &mut Vga, args: Option<&[u8]>) {
    match args {
        Some(arg) if bytes_eq(arg, b"poll") => match crate::graphics::virtio::force_polling() {
            Ok(()) => screen.write_string("  GPU completion forced to bounded polling.\n"),
            Err(reason) => {
                screen.write_string("  Cannot switch completion mode: ");
                screen.write_string(reason);
                screen.write_string("\n");
            }
        },
        Some(arg) if bytes_eq(arg, b"on") => match crate::graphics::virtio::enable_irq_mode() {
            Ok(()) => screen.write_string("  VirtIO-GPU MSI-X completion enabled.\n"),
            Err(reason) => {
                screen.write_string("  MSI-X unavailable; polling remains active: ");
                screen.write_string(reason);
                screen.write_string("\n");
            }
        },
        _ => {}
    }
    let d = crate::graphics::virtio::irq_diagnostics();
    crate::serial_write(b"[G31-IRQ] mode=");
    crate::serial_write(d.mode.as_bytes());
    crate::serial_write(b" received=");
    crate::serial_dec(d.irq_received);
    crate::serial_write(b" queue=");
    crate::serial_dec(d.queue_interrupts);
    crate::serial_write(b" config=");
    crate::serial_dec(d.configuration_interrupts);
    crate::serial_write(b" completed=");
    crate::serial_dec(d.completed_requests);
    crate::serial_write(b" irq_completed=");
    crate::serial_dec(d.irq_completions);
    crate::serial_write(b" scheduler_wakeups=");
    crate::serial_dec(d.scheduler_wakeups);
    crate::serial_write(b" waiter_resumed=");
    crate::serial_dec(d.waiter_resumes);
    crate::serial_write(b" used_advance=");
    crate::serial_dec(d.used_ring_advances);
    crate::serial_write(b" poll_completed=");
    crate::serial_dec(d.polling_completions);
    crate::serial_write(b" spurious=");
    crate::serial_dec(d.spurious_interrupts);
    crate::serial_write(b" timeout=");
    crate::serial_dec(d.timeouts);
    crate::serial_write(b" reset=");
    crate::serial_dec(d.resets);
    crate::serial_write(b" stale=");
    crate::serial_dec(d.stale_generations);
    crate::serial_write(b"\r\n");
    screen.write_string("  GPU IRQ mode: ");
    screen.write_string(d.mode);
    screen.write_string("\n");
    screen.write_string("  IRQ received: ");
    screen_decimal(screen, d.irq_received);
    screen.write_string("  completed: ");
    screen_decimal(screen, d.completed_requests);
    screen.write_string("\n");
    screen.write_string("  IRQ completions: ");
    screen_decimal(screen, d.irq_completions);
    screen.write_string("  poll completions: ");
    screen_decimal(screen, d.polling_completions);
    screen.write_string("\n");
    screen.write_string("  spurious: ");
    screen_decimal(screen, d.spurious_interrupts);
    screen.write_string("  timeouts: ");
    screen_decimal(screen, d.timeouts);
    screen.write_string("\n");
}

fn screen_decimal(screen: &mut Vga, value: u64) {
    let mut digits = [0u8; 20];
    let mut n = value;
    let mut used = 0;
    loop {
        digits[used] = b'0' + (n % 10) as u8;
        used += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for i in (0..used).rev() {
        screen.write_byte(digits[i]);
    }
}

fn cmd_about(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Cyan, Color::Black));
    screen.write_string("\n");
    screen.write_string("  _   __           ____  _____\n");
    screen.write_string(" | | / /__  __  __/ __ \\/ ___/\n");
    screen.write_string(" | |/ / _ \\/ / / / / / /\\__ \\ \n");
    screen.write_string(" |___/\\___/\\__, /\\____/____/  \n");
    screen.write_string("          /____/              \n\n");

    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("  VeyOS v0.1.0\n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  A bare-metal OS written in Assembly + Rust\n");
    screen.write_string("  Bootloader: x86 Real Mode -> Protected Mode -> Long Mode (64-bit)\n");
    screen.write_string("  Kernel: Rust (no_std, no_main)\n");
    screen.write_string("  Author: CongMC\n");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Welcome to VeyOS.\n\n");
}

fn cmd_cpuinfo(screen: &mut Vga) {
    use crate::smp;
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    screen.write_string("  VeyOS CPU Topology\n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  BSP APIC ID: ");
    screen_decimal(screen, smp::bsp_apic_id() as u64);
    screen.write_string("\n");
    for index in 0..smp::cpu_count() {
        if let Some((logical, apic, state)) = smp::cpu_state(index) {
            screen.write_string("  CPU");
            screen_decimal(screen, logical as u64);
            screen.write_string(": APIC ");
            screen_decimal(screen, apic as u64);
            screen.write_string(" ");
            if index == 0 {
                screen.write_string("ONLINE (BSP)\n");
            } else {
                screen.write_string(smp::state_name(state));
                screen.write_string(" (AP)\n");
            }
            crate::serial_write(b"[CPUINFO] logical=");
            crate::serial_dec(logical as u64);
            crate::serial_write(b" apic=");
            crate::serial_dec(apic as u64);
            crate::serial_write(b" state=");
            crate::serial_write(smp::state_name(state).as_bytes());
            crate::serial_write(b"\r\n");
        }
    }
    screen.write_string("  ACPI entries: ");
    screen_decimal(screen, smp::acpi_record_count() as u64);
    screen.write_string("  Enabled entries: ");
    screen_decimal(screen, smp::enabled_record_count() as u64);
    screen.write_string("  Disabled entries: ");
    screen_decimal(screen, smp::disabled_record_count() as u64);
    screen.write_string("\n  Bootstrap slots: ");
    screen_decimal(screen, smp::cpu_count() as u64);
    screen.write_string("  Online: ");
    screen_decimal(screen, smp::online_count() as u64);
    screen.write_string("\n  Scheduler CPUs: ");
    screen_decimal(screen, smp::scheduler_cpu_count() as u64);
    screen.write_string("\n");
}

fn cmd_schedstat(screen: &mut Vga) {
    use crate::smp::scheduler;
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    screen.write_string("  VeyOS SMP Kernel Scheduler\n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Active scheduler CPUs: ");
    screen_decimal(screen, scheduler::scheduler_cpu_count() as u64);
    screen.write_string("  (userspace scheduler remains BSP-only)\n");
    for cpu in 0..crate::smp::cpu_count() {
        let stats = scheduler::stats(cpu);
        crate::serial_write(b"[SCHEDSTAT] cpu=");
        crate::serial_dec(cpu as u64);
        crate::serial_write(b" active=");
        crate::serial_write(if stats.active { b"yes" } else { b"no" });
        crate::serial_write(b" switches=");
        crate::serial_dec(stats.switches);
        crate::serial_write(b" timer=");
        crate::serial_dec(stats.timer_interrupts);
        crate::serial_write(b" preempt=");
        crate::serial_dec(stats.timer_switches);
        crate::serial_write(b" runq=");
        crate::serial_dec(stats.runnable as u64);
        crate::serial_write(b" tasks=");
        crate::serial_dec(stats.executed_tasks);
        crate::serial_write(b" ipi-rx=");
        crate::serial_dec(stats.reschedule_ipis_received);
        crate::serial_write(b" ipi-tx=");
        crate::serial_dec(stats.reschedule_ipis_sent);
        crate::serial_write(b" wake=");
        crate::serial_dec(stats.wakeups);
        crate::serial_write(b"\r\n");
        screen.write_string("  CPU");
        screen_decimal(screen, cpu as u64);
        screen.write_string(if stats.active {
            ": ACTIVE switches="
        } else {
            ": PARKED switches="
        });
        screen_decimal(screen, stats.switches);
        screen.write_string(" timer=");
        screen_decimal(screen, stats.timer_interrupts);
        screen.write_string(" preempt=");
        screen_decimal(screen, stats.timer_switches);
        screen.write_string(" runq=");
        screen_decimal(screen, stats.runnable as u64);
        screen.write_string(" tasks=");
        screen_decimal(screen, stats.executed_tasks);
        screen.write_string(" ipi-rx=");
        screen_decimal(screen, stats.reschedule_ipis_received);
        screen.write_string(" ipi-tx=");
        screen_decimal(screen, stats.reschedule_ipis_sent);
        screen.write_string(" wake=");
        screen_decimal(screen, stats.wakeups);
        screen.write_string("\n");
    }
}

fn cmd_smptest(screen: &mut Vga) {
    crate::serial_write(b"[SMP-TEST] starting bounded kernel workers\r\n");
    match crate::smp::scheduler::run_validation() {
        Ok(()) => {
            let (started, reaped, overlaps, atomic, woke, locked) =
                crate::smp::scheduler::worker_test_results();
            // Emit the evidence before framebuffer presentation. This keeps
            // serial diagnostics available even if a display backend stalls.
            crate::serial_write(b"[SMP-TEST] PASS workers=");
            crate::serial_dec(started as u64);
            crate::serial_write(b" reaped=");
            crate::serial_dec(reaped as u64);
            crate::serial_write(b" overlaps=");
            crate::serial_dec(overlaps);
            crate::serial_write(b" atomic=");
            crate::serial_dec(atomic);
            crate::serial_write(b" wake=");
            crate::serial_write(if woke { b"yes" } else { b"no" });
            crate::serial_write(b" locked=");
            crate::serial_dec(locked as u64);
            crate::serial_write(b"\r\n");
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  PASS workers=");
            screen_decimal(screen, started as u64);
            screen.write_string(" reaped=");
            screen_decimal(screen, reaped as u64);
            screen.write_string(" cross-CPU-overlaps=");
            screen_decimal(screen, overlaps);
            screen.write_string(" atomic=");
            screen_decimal(screen, atomic);
            screen.write_string(" wakeup=");
            screen.write_string(if woke { "yes" } else { "no" });
            screen.write_string(" locked=");
            screen_decimal(screen, locked as u64);
            screen.write_string("\n");
        }
        Err(reason) => {
            crate::serial_write(b"[SMP-TEST] FAIL: ");
            crate::serial_write(reason.as_bytes());
            crate::serial_write(b"\r\n");
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  FAIL: ");
            screen.write_string(reason);
            screen.write_string("\n");
        }
    }
    screen.set_color(ColorCode::new(Color::White, Color::Black));
}

fn cmd_echo(screen: &mut Vga, args: Option<&[u8]>) {
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("  ");
    if let Some(text) = args {
        write_bytes(screen, text);
    }
    screen.write_string("\n");
}

fn cmd_moon(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("\n");
    screen.write_string("        _..._      \n");
    screen.write_string("      .:::::::.    \n");
    screen.write_string("     :::::::::::   \n");
    screen.write_string("     :::::::::::   \n");
    screen.write_string("     `:::::::::'   \n");
    screen.write_string("       `':::''     \n");
    screen.write_string("         `'`       \n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("     The moon is   \n");
    screen.write_string("     always there  \n\n");
}

fn cmd_status(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  System Status:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    let items: &[(&str, &str, bool)] = &[
        ("VGA Driver", "Active", true),
        ("Long Mode", "64-bit", true),
        ("IDT", "Loaded (256)", true),
        ("PIC", "Remapped", true),
        ("Keyboard", "PS/2/i8042", crate::keyboard::is_available()),
        (
            "USB Keyboard",
            "xHCI HID",
            crate::drivers::usb_keyboard_debug().ready,
        ),
        ("Driver Core", "Built-in .rs", true),
        ("ADRV Loader", "registry ready", true),
        ("Shell", "Running", true),
        ("Memory Mgr", "PMM Active", true),
        ("Filesystem", "ramfs", crate::fs::is_initialized()),
        ("Dynamic .adrv", "loadable", true),
    ];

    for (label, value, ok) in items {
        screen.write_string("  ");
        if *ok {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("[ OK ] ");
        } else {
            screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
            screen.write_string("[ -- ] ");
        }
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(label);
        screen.write_string(": ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string(value);
        screen.write_string("\n");
    }

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");
    let (px_w, px_h) = screen.pixel_size();
    let (cols, rows) = screen.text_size();
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Display: ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(if screen.is_gop() { "GOP " } else { "VGA " });
    write_number(screen, px_w as u32);
    screen.write_string("x");
    write_number(screen, px_h as u32);
    screen.write_string(" text ");
    write_number(screen, cols as u32);
    screen.write_string("x");
    write_number(screen, rows as u32);
    screen.write_string("\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Memory:  ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    write_number(screen, crate::pmm::free_mb() as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" MB free / ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, crate::pmm::total_mb() as u32);
    screen.write_string(" MB total\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  FS:      ramfs, ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, crate::fs::file_count() as u32);
    screen.write_string(" files\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  ADRV:    ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, crate::adrv::loaded_count() as u32);
    screen.write_string(" loaded\n");

    let driver_status = crate::drivers::status();
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  PCI:     ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, driver_status.pci_devices as u32);
    screen.write_string(" functions\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  USB:     ");
    if let Some(xhci) = driver_status.xhci {
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("xHCI ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string("bus ");
        write_number(screen, xhci.bus as u32);
        screen.write_string(" dev ");
        write_number(screen, xhci.device as u32);
        screen.write_string(" fn ");
        write_number(screen, xhci.function as u32);
        screen.write_string(" mmio=");
        write_hex64(screen, xhci.mmio_base);
        screen.write_string("\n");

        if let Some(info) = driver_status.xhci_info {
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  xHCI:    ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            screen.write_string("ver ");
            write_hex16(screen, info.hci_version);
            screen.write_string(" ports ");
            write_number(screen, info.max_ports as u32);
            screen.write_string(" run ");
            screen.write_string(if info.basic_started { "yes" } else { "no" });
            screen.write_string(" own ");
            screen.write_string(if info.ownership_handoff { "yes" } else { "no" });
            screen.write_string(" conn ");
            write_number(screen, info.connected_ports as u32);
            screen.write_string(" en ");
            write_number(screen, info.enabled_ports as u32);
            screen.write_string(" rst ");
            write_number(screen, info.reset_ports as u32);
            screen.write_string("\n");
        }
    } else {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("No xHCI detected\n");
    }

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Storage: ");
    if driver_status.sata_ready {
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("AHCI SATA ready (Type 'storage' for details)\n");
    } else if driver_status.ahci.is_some() {
        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
        screen.write_string("AHCI detected (No active SATA disk)\n");
    } else {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("No SATA controller\n");
    }
}

fn cmd_free(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Memory Information (VeyOS PMM / Heap):\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  --------------------------------------------------\n");

    let total_mb = crate::pmm::total_mb();
    let free_mb = crate::pmm::free_mb();
    let used_mb = total_mb.saturating_sub(free_mb);

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Physical RAM: ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, total_mb as u32);
    screen.write_string(" MB total | ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    write_number(screen, free_mb as u32);
    screen.write_string(" MB free | ");
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    write_number(screen, used_mb as u32);
    screen.write_string(" MB used\n");

    let (heap_used, heap_free) = crate::heap::stats();
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Kernel Heap:  ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, ((heap_used + heap_free) / 1024) as u32);
    screen.write_string(" KB total | ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    write_number(screen, (heap_free / 1024) as u32);
    screen.write_string(" KB free | ");
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    write_number(screen, (heap_used / 1024) as u32);
    screen.write_string(" KB used\n");
}

fn cmd_cpu(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Processor & Clock Information:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  --------------------------------------------------\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Architecture: ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("x86_64 Long Mode (64-bit)\n");

    let clk = crate::vdba::timer::active_clocksource_name();
    let freq = crate::vdba::timer::active_clocksource_frequency_hz();
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Clocksource:  ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string(clk);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" @ ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, (freq / 1_000_000) as u32);
    screen.write_string(" MHz (");
    write_number(screen, (freq % 1_000_000) as u32);
    screen.write_string(" Hz)\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Kernel Tick:  ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("LAPIC Timer (1000 Hz / 1ms periodic)\n");
}

fn cmd_sysinfo(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  VeyOS System Information:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  --------------------------------------------------\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  OS:          ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string("VeyOS v0.1.0\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Target:      ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string("x86_64-veyos (Freestanding Kernel)\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Boot Mode:   ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(if screen.is_gop() {
        "UEFI GOP"
    } else {
        "BIOS VGA"
    });
    screen.write_string("\n");

    let uptime_ms = crate::vdba::timer::now_ms();
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Uptime:      ");
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    write_number(screen, (uptime_ms / 1000) as u32);
    screen.write_string(" sec (");
    write_number(screen, uptime_ms as u32);
    screen.write_string(" ms)\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Ticks:       ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, crate::vdba::timer::tick::tick_count() as u32);
    screen.write_string("\n");
}

fn cmd_devinfo(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  VDBA Registered Device Tree:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  --------------------------------------------------\n");

    let dev_count = crate::vdba::device_count();
    let drv_count = crate::vdba::driver_count();

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  Devices: ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, dev_count as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" registered | Drivers: ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, drv_count as u32);
    screen.write_string(" registered\n");

    crate::vdba::for_each_device(|dev| {
        screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
        screen.write_string("  [");
        match dev.class {
            crate::vdba::device::DeviceClass::Block => screen.write_string("BLOCK  ] "),
            crate::vdba::device::DeviceClass::Input => screen.write_string("INPUT  ] "),
            crate::vdba::device::DeviceClass::Display => screen.write_string("DISPLAY] "),
            crate::vdba::device::DeviceClass::Network => screen.write_string("NET    ] "),
            crate::vdba::device::DeviceClass::Serial => screen.write_string("SERIAL ] "),
            crate::vdba::device::DeviceClass::Bus => screen.write_string("BUS    ] "),
            crate::vdba::device::DeviceClass::Usb => screen.write_string("USB    ] "),
            crate::vdba::device::DeviceClass::Unknown => screen.write_string("OTHER  ] "),
        }
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        write_bytes(screen, &dev.name[..dev.name_len]);
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string(" (id=");
        write_number(screen, dev.id.as_u32());
        screen.write_string(")\n");
    });
}

fn cmd_disk(screen: &mut Vga) {
    cmd_storage(screen);
    if let Some(drive) = crate::drivers::ahci::get_active_drive() {
        print_vdfs_info(screen, drive);
    }
}

fn cmd_storage(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Storage / AHCI SATA Status:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    let driver_status = crate::drivers::status();
    if let Some(ahci) = driver_status.ahci {
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string("  AHCI HBA: B/D/F ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        write_number(screen, ahci.bus as u32);
        screen.write_string(":");
        write_number(screen, ahci.device as u32);
        screen.write_string(":");
        write_number(screen, ahci.function as u32);
        screen.write_string(" (ABAR: ");
        write_hex64(screen, ahci.abar);
        screen.write_string(")\n");

        if let Some(drive) = crate::drivers::ahci::get_active_drive() {
            use crate::block::BlockDevice;
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  SATA Drive: Port ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, drive.port_num as u32);
            screen.write_string(" | Sectors: ");
            write_number(screen, drive.block_count() as u32);
            screen.write_string(" (");
            write_number(screen, (drive.block_count() * 512 / (1024 * 1024)) as u32);
            screen.write_string(" MB)\n");
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            screen.write_string("  Block Size: 512 bytes | Status: Ready\n");
        } else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  No active SATA drive attached\n");
        }
    } else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  No AHCI controller detected on PCI bus\n");
    }
}

fn cmd_vdfs(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(drive) = crate::drivers::ahci::get_active_drive() else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Error: No active SATA drive attached for VDFS.\n");
        return;
    };

    let Some(args) = args else {
        print_vdfs_info(screen, drive);
        return;
    };

    let (subcmd, rest) = split_command_args(args);
    if bytes_eq(subcmd, b"info") || bytes_eq(subcmd, b"status") {
        print_vdfs_info(screen, drive);
    } else if bytes_eq(subcmd, b"format") {
        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
        screen.write_string("  Formatting SATA drive with VDFS (4KB Blocks)...\n");
        match crate::vdfs::Vdfs::format(drive) {
            Ok(_) => {
                screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
                screen.write_string("  VDFS Format completed successfully!\n");
            }
            Err(e) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  VDFS Format failed: ");
                print_vdfs_error(screen, e);
            }
        }
    } else if bytes_eq(subcmd, b"format-v2") {
        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
        screen.write_string("  VDFS v2 format requires an entirely zeroed blank disk.\n");
        match crate::vdfs::Vdfs::format_journaled(drive) {
            Ok(mut fs) => match fs.unmount() {
                Ok(()) => {
                    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
                    screen.write_string("  Journaled VDFS v2 format completed.\n");
                }
                Err(error) => {
                    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                    screen.write_string("  VDFS v2 format flush failed: ");
                    print_vdfs_error(screen, error);
                }
            },
            Err(error) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  VDFS v2 format refused or failed: ");
                print_vdfs_error(screen, error);
            }
        }
    } else if bytes_eq(subcmd, b"ls") || bytes_eq(subcmd, b"dir") {
        match crate::vdfs::Vdfs::mount(drive) {
            Ok(mut fs) => {
                screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
                screen.write_string("  VDFS Root Directory (Inode 1):\n");
                screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
                screen.write_string("  --------------------------------------------------\n");

                let _ = fs.for_each_entry(1, |entry| {
                    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
                    screen.write_string("  [");
                    if entry.entry_type == crate::vdfs::INODE_TYPE_DIR as u8 {
                        screen.write_string("DIR ] ");
                    } else {
                        screen.write_string("FILE] ");
                    }
                    screen.set_color(ColorCode::new(Color::White, Color::Black));
                    write_bytes(screen, entry.name_bytes());
                    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
                    screen.write_string(" (ino=");
                    write_number(screen, entry.ino);
                    screen.write_string(")\n");
                });
            }
            Err(e) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  VDFS Mount failed: ");
                print_vdfs_error(screen, e);
            }
        }
    } else if bytes_eq(subcmd, b"stat") {
        let Some(fname_bytes) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: vdfs stat <path>\n");
            return;
        };
        let Ok(fname) = core::str::from_utf8(fname_bytes) else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Invalid filename encoding\n");
            return;
        };

        let mut path_buf = [0u8; 128];
        let resolved = resolve_path_str(fname.trim(), &mut path_buf);

        match crate::vdfs::Vdfs::mount(drive) {
            Ok(mut fs) => match fs.lookup_path(resolved) {
                Ok(ino) => match fs.read_inode(ino) {
                    Ok(inode) => {
                        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
                        screen.write_string("  Inode ");
                        write_number(screen, inode.ino);
                        screen.write_string(" Stat:\n");
                        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                        screen.write_string("  Type: ");
                        screen.set_color(ColorCode::new(Color::White, Color::Black));
                        screen.write_string(if inode.file_type == crate::vdfs::INODE_TYPE_DIR {
                            "Directory"
                        } else {
                            "Regular File"
                        });
                        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                        screen.write_string(" | Size: ");
                        screen.set_color(ColorCode::new(Color::White, Color::Black));
                        write_number(screen, inode.size_bytes as u32);
                        screen.write_string(" bytes | Blocks: ");
                        write_number(screen, inode.blocks_allocated as u32);
                        screen.write_string("\n");
                    }
                    Err(e) => print_vdfs_error(screen, e),
                },
                Err(e) => print_vdfs_error(screen, e),
            },
            Err(e) => print_vdfs_error(screen, e),
        }
    } else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string(
            "  Available: info, format (v1), format-v2 (blank disk only), ls, stat\n",
        );
    }
}

fn print_vdfs_info<D: crate::block::BlockDevice>(screen: &mut Vga, drive: &mut D) {
    match crate::vdfs::Vdfs::mount(drive) {
        Ok(fs) => {
            screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
            screen.write_string("  VDFS Filesystem Superblock:\n");
            screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
            screen.write_string("  ---------------------------------\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Magic: ");
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("VDFS (0x53464456)\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Version: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.version);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Block Size: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.block_size);
            screen.write_string(" bytes\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Total Blocks: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.total_blocks as u32);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Free Blocks: ");
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            write_number(screen, fs.sb.free_blocks as u32);
            screen.write_string("\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Inodes: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.inode_count);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Free Inodes: ");
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            write_number(screen, fs.sb.free_inodes);
            screen.write_string("\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Root Inode: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.root_inode);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Mounts: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, fs.sb.mount_count);
            screen.write_string("\n");
        }
        Err(crate::vdfs::VdfsError::RecoveryRequired) => {
            crate::serial_write(
                b"[VDFS] refusing dirty v1 image; automatic recovery/formatting not performed\r\n",
            );
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen
                .write_string("  VDFS is dirty; v1 has no recovery log. Media was not modified.\n");
        }
        Err(crate::vdfs::VdfsError::CorruptedMetadata) => {
            crate::serial_write(
                b"[VDFS] metadata validation failed; mount rejected without repair\r\n",
            );
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  VDFS metadata is inconsistent; mount rejected.\n");
        }
        Err(crate::vdfs::VdfsError::InvalidSuperblock) => {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string(
                "  No supported clean VDFS image. No automatic formatting was performed.\n",
            );
        }
        Err(_) => {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string(
                "  VDFS not formatted or invalid superblock. Type 'vdfs format' to initialize.\n",
            );
        }
    }
}

fn print_vdfs_error(screen: &mut Vga, err: crate::vdfs::VdfsError) {
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    match err {
        crate::vdfs::VdfsError::InvalidSuperblock => screen.write_string("Invalid Superblock\n"),
        crate::vdfs::VdfsError::DiskTooSmall => screen.write_string("Disk Too Small\n"),
        crate::vdfs::VdfsError::IoError(_) => screen.write_string("Block Device I/O Error\n"),
        crate::vdfs::VdfsError::NoFreeSpace => screen.write_string("No Free Space on Disk\n"),
        crate::vdfs::VdfsError::NoFreeInodes => screen.write_string("No Free Inodes Available\n"),
        crate::vdfs::VdfsError::FileNotFound => screen.write_string("File Not Found\n"),
        crate::vdfs::VdfsError::FileAlreadyExists => screen.write_string("File Already Exists\n"),
        crate::vdfs::VdfsError::NotADirectory => screen.write_string("Not a Directory\n"),
        crate::vdfs::VdfsError::NotAFile => screen.write_string("Not a Regular File\n"),
        crate::vdfs::VdfsError::NameTooLong => {
            screen.write_string("Filename Exceeds Max Length (54 bytes)\n")
        }
        crate::vdfs::VdfsError::DirectoryFull => screen.write_string("Directory Full\n"),
        crate::vdfs::VdfsError::InvalidInode => screen.write_string("Invalid Inode Number\n"),
        crate::vdfs::VdfsError::BufferTooSmall => screen.write_string("Buffer Too Small\n"),
        crate::vdfs::VdfsError::OutOfBounds => screen.write_string("Block Address Out of Bounds\n"),
        crate::vdfs::VdfsError::DirectoryNotEmpty => screen.write_string("Directory Not Empty\n"),
        crate::vdfs::VdfsError::CorruptedMetadata => {
            screen.write_string("Corrupted Metadata Checksum\n")
        }
        crate::vdfs::VdfsError::RecoveryRequired => {
            screen.write_string("Filesystem left dirty; VDFS v1 recovery is unsupported\n")
        }
        crate::vdfs::VdfsError::NoMemory => screen.write_string("Kernel Memory Exhausted\n"),
    }
}

fn cmd_usbports(screen: &mut Vga, refresh: bool) {
    let driver_status = if refresh {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("  Reading current xHCI port state...\n");
        crate::drivers::refresh_xhci()
    } else {
        crate::drivers::status()
    };
    let Some(info) = driver_status.xhci_info else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  No xHCI info. Run status after driver init.\n");
        return;
    };

    if let Some(active) = crate::vdba::usb::xhci::get_info() {
        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
        screen.write_string("  VDBA live root ports (connection + enumeration):\n");
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string("  controller ports=");
        write_number(screen, active.max_ports as u32);
        screen.write_string(" keyboard=");
        if crate::vdba::usb_keyboard_available() {
            screen.write_string("ready port=");
            if let Some(port) = crate::vdba::usb::xhci::keyboard_port_id() {
                write_number(screen, port as u32);
            }
        } else { screen.write_string("none"); }
        screen.write_string("\n");
        for port in 1..=active.max_ports {
            if let Some(raw) = crate::vdba::usb::xhci::root_port_status(port) {
                screen.write_string("  p"); write_number(screen, port as u32);
                screen.write_string(if raw & 1 != 0 { " connected" } else { " disconnected" });
                screen.write_string(" speed="); write_number(screen, (raw >> 10) & 0xf);
                if let Some(kind) = crate::vdba::usb::xhci::enumerated_kind_on_port(port) {
                    screen.write_string(" enumerated="); screen.write_string(kind);
                }
                screen.write_string("\n");
            }
        }
    }

    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  xHCI Port Status:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  ports ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.max_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" own ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(if info.ownership_handoff { "yes" } else { "no" });
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" power ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.powered_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" conn ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.connected_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" en ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.enabled_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" rst ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.reset_ports as u32);
    screen.write_string("\n");

    let limit = (info.max_ports as usize).min(crate::drivers::xhci::MAX_DEBUG_PORTS);
    for port in 0..limit {
        let raw = info.portsc_raw[port];
        let ccs = raw & 0x1 != 0;
        let ped = raw & 0x2 != 0;
        let pp = raw & (1 << 9) != 0;
        let speed = (raw >> 10) & 0xF;
        let change = (raw >> 17) & 0x7F;

        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("  p");
        write_number(screen, (port + 1) as u32);
        screen.write_string(": ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        write_hex32(screen, raw);
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(" ccs=");
        screen.write_byte(if ccs { b'1' } else { b'0' });
        screen.write_string(" ped=");
        screen.write_byte(if ped { b'1' } else { b'0' });
        screen.write_string(" pp=");
        screen.write_byte(if pp { b'1' } else { b'0' });
        screen.write_string(" spd=");
        write_number(screen, speed);
        screen.write_string(" chg=");
        write_hex32(screen, change);
        screen.write_string("\n");
    }

    if info.max_ports as usize > crate::drivers::xhci::MAX_DEBUG_PORTS {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("  Only first 32 ports shown.\n");
    }
}

fn cmd_usb_reset(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: rst <port>\n");
        return;
    };

    let Some(port) = parse_u8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: rst <port>\n");
        return;
    };

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  Resetting xHCI port ");
    write_number(screen, port as u32);
    screen.write_string("...\n");

    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Runtime port reset is disabled: active VDBA slot/ring teardown is not implemented.\n");
    screen.write_string("  Inspect state with 'usb scan'; reconnect or reboot to re-enumerate.\n");
    let _ = port;
}

fn cmd_usb_keyboard(screen: &mut Vga, _args: Option<&[u8]>) {
    // Diagnostic only: reinitializing through drivers/xhci would reset the
    // controller already owned by VDBA and invalidate its rings/slot state.
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  USB keyboard status (VDBA controller):\n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  keyboard=");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(if crate::vdba::usb_keyboard_available() { "ready" } else { "not enumerated" });
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" port=");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    if let Some(port) = crate::vdba::usb::xhci::keyboard_port_id() {
        write_number(screen, port as u32);
    } else { screen.write_string("-"); }
    screen.write_string("\n");
}

fn cmd_gfxinfo(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Active software display:\n");
    let Some((width, height, stride, base, format, shadow)) = screen.gfx_properties() else {
        screen.write_string("  no framebuffer (VGA text fallback)\n");
        return;
    };
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  base="); write_hex64(screen, base);
    screen.write_string(" mode="); write_number(screen, width as u32);
    screen.write_byte(b'x'); write_number(screen, height as u32);
    screen.write_string(" pitch_pixels="); write_number(screen, stride as u32);
    screen.write_string(" format="); screen.write_string(if format == 0 { "RGBX" } else { "BGRX" });
    screen.write_string(" mapping=UC(PWT+PCD) shadow=");
    screen.write_string(if shadow { "RAM" } else { "direct MMIO" });
    screen.write_string("\n");
}

fn cmd_dmesg(screen: &mut Vga) {
    let mut bytes = [0u8; 2048];
    let len = crate::serial_log_snapshot(&mut bytes);
    if len == 0 { screen.write_string("  log buffer empty\n"); return; }
    match core::str::from_utf8(&bytes[..len]) {
        Ok(text) => screen.write_string(text),
        Err(_) => screen.write_string("  log contains non-UTF8 bytes; see serial console\n"),
    }
}

#[allow(dead_code)]
fn print_usb_status(screen: &mut Vga, info: crate::drivers::xhci::XhciInfo) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  xHCI Port Status:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  ports ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.max_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" own ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string(if info.ownership_handoff { "yes" } else { "no" });
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" power ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.powered_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" conn ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.connected_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" en ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.enabled_ports as u32);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" rst ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_number(screen, info.reset_ports as u32);
    screen.write_string("\n");

    let limit = (info.max_ports as usize).min(crate::drivers::xhci::MAX_DEBUG_PORTS);
    for port in 0..limit {
        let raw = info.portsc_raw[port];
        print_usb_port_line(screen, port, raw);
    }
}

#[allow(dead_code)]
fn print_usb_port_line(screen: &mut Vga, port: usize, raw: u32) {
    let ccs = raw & 0x1 != 0;
    let ped = raw & 0x2 != 0;
    let pp = raw & (1 << 9) != 0;
    let speed = (raw >> 10) & 0xF;
    let change = (raw >> 17) & 0x7F;

    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string("  p");
    write_number(screen, (port + 1) as u32);
    screen.write_string(": ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    write_hex32(screen, raw);
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string(" ccs=");
    screen.write_byte(if ccs { b'1' } else { b'0' });
    screen.write_string(" ped=");
    screen.write_byte(if ped { b'1' } else { b'0' });
    screen.write_string(" pp=");
    screen.write_byte(if pp { b'1' } else { b'0' });
    screen.write_string(" spd=");
    write_number(screen, speed);
    screen.write_string(" chg=");
    write_hex32(screen, change);
    screen.write_string("\n");
}

fn cmd_color(screen: &mut Vga, args: Option<&[u8]>) {
    if let Some(num) = args {
        let mut value: u8 = 0;
        let mut valid = false;
        for &ch in num {
            if ch.is_ascii_digit() {
                value = value * 10 + (ch - b'0');
                valid = true;
            }
        }
        if valid && value <= 15 {
            let color = match value {
                0 => Color::Black,
                1 => Color::Blue,
                2 => Color::Green,
                3 => Color::Cyan,
                4 => Color::Red,
                5 => Color::Magenta,
                6 => Color::Brown,
                7 => Color::LightGray,
                8 => Color::DarkGray,
                9 => Color::LightBlue,
                10 => Color::LightGreen,
                11 => Color::LightCyan,
                12 => Color::LightRed,
                13 => Color::Pink,
                14 => Color::Yellow,
                _ => Color::White,
            };
            screen.set_color(ColorCode::new(color, Color::Black));
            screen.write_string("  Color changed!\n");
            return;
        }
    }
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string("  Usage: color <0-15>\n");
}

fn cmd_cd(screen: &mut Vga, args: Option<&[u8]>) {
    let target = match args {
        Some(a) => match core::str::from_utf8(a) {
            Ok(s) => s.trim(),
            Err(_) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  Invalid path encoding\n");
                return;
            }
        },
        None => "/usrs/guest",
    };

    let creds = crate::vfs::Credentials::GUEST;
    let cwd = get_cwd();

    let mut path_buf = [0u8; crate::vfs::MAX_PATH];
    let canonical = match crate::vfs::normalize_path(target, cwd, &mut path_buf) {
        Ok(c) => c,
        Err(e) => {
            print_vfs_error(screen, e);
            return;
        }
    };

    match crate::vfs::stat(canonical, "/", &creds) {
        Ok(meta) => {
            if meta.is_dir() {
                set_cwd(canonical);
            } else {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  Not a directory: ");
                screen.write_string(target);
                screen.write_string("\n");
            }
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_pwd(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    screen.write_string("  ");
    screen.write_string(get_cwd());
    screen.write_string("\n");
}

fn cmd_ls(screen: &mut Vga, args: Option<&[u8]>) {
    let target = match args {
        Some(a) => match core::str::from_utf8(a) {
            Ok(s) => s.trim(),
            Err(_) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  Invalid path encoding\n");
                return;
            }
        },
        None => get_cwd(),
    };

    let creds = crate::vfs::Credentials::GUEST;
    let handle = match crate::vfs::open_dir(target, get_cwd(), &creds) {
        Ok(h) => h,
        Err(e) => {
            print_vfs_error(screen, e);
            return;
        }
    };

    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Directory: ");
    screen.write_string(target);
    screen.write_string("\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  --------------------------------------------------\n");

    let mut count = 0usize;
    while let Ok(Some(entry)) = crate::vfs::read_dir(handle) {
        count += 1;
        let name = entry.name_str().unwrap_or("<?>");
        screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
        screen.write_string("  [");
        if entry.file_type == crate::vfs::VfsFileType::Directory {
            screen.write_string("DIR ] ");
        } else {
            screen.write_string("FILE] ");
        }
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string(name);
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string(" (ino=");
        write_number(screen, entry.ino as u32);
        screen.write_string(")\n");
    }

    let _ = crate::vfs::close_dir(handle);

    if count == 0 {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("  <empty>\n");
    }
}

fn cmd_mkdir(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: mkdir <path>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    match crate::vfs::mkdir(path_str.trim(), 0o755, get_cwd(), &creds) {
        Ok(()) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Created directory '");
            screen.write_string(path_str.trim());
            screen.write_string("'\n");
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_cat(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: cat <path>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    let handle = match crate::vfs::open(
        path_str.trim(),
        crate::vfs::OpenFlags::READ,
        0,
        get_cwd(),
        &creds,
    ) {
        Ok(h) => h,
        Err(e) => {
            print_vfs_error(screen, e);
            return;
        }
    };

    let mut buf = [0u8; 1024];
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    loop {
        match crate::vfs::read(handle, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for &byte in &buf[..n] {
                    match byte {
                        b'\n' => screen.write_string("\n"),
                        0x20..=0x7E | b'\t' => screen.write_byte(byte),
                        _ => screen.write_byte(b'.'),
                    }
                }
            }
            Err(e) => {
                print_vfs_error(screen, e);
                break;
            }
        }
    }
    let _ = crate::vfs::close(handle);
    screen.write_string("\n");
}

fn cmd_write(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: write <path> <text>\n");
        return;
    };
    let Some((path_bytes, data)) = split_once_space(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: write <path> <text>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(path_bytes) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    let flags = crate::vfs::OpenFlags::WRITE
        | crate::vfs::OpenFlags::CREATE
        | crate::vfs::OpenFlags::TRUNCATE;

    match crate::vfs::open(path_str.trim(), flags, 0o644, get_cwd(), &creds) {
        Ok(handle) => {
            match crate::vfs::write(handle, data) {
                Ok(n) => {
                    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
                    screen.write_string("  Wrote ");
                    write_number(screen, n as u32);
                    screen.write_string(" bytes to '");
                    screen.write_string(path_str.trim());
                    screen.write_string("'\n");
                }
                Err(e) => print_vfs_error(screen, e),
            }
            let _ = crate::vfs::close(handle);
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_touch(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: touch <path>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    let flags = crate::vfs::OpenFlags::WRITE | crate::vfs::OpenFlags::CREATE;
    match crate::vfs::open(path_str.trim(), flags, 0o644, get_cwd(), &creds) {
        Ok(handle) => {
            let _ = crate::vfs::close(handle);
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Touched '");
            screen.write_string(path_str.trim());
            screen.write_string("'\n");
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_rm(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: rm <path>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    let path = path_str.trim();

    match crate::vfs::unlink(path, get_cwd(), &creds) {
        Ok(()) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Removed '");
            screen.write_string(path);
            screen.write_string("'\n");
        }
        Err(crate::vfs::VfsError::IsADirectory) => {
            match crate::vfs::rmdir(path, get_cwd(), &creds) {
                Ok(()) => {
                    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
                    screen.write_string("  Removed directory '");
                    screen.write_string(path);
                    screen.write_string("'\n");
                }
                Err(e) => print_vfs_error(screen, e),
            }
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_stat(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: stat <path>\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let creds = crate::vfs::Credentials::GUEST;
    match crate::vfs::stat(path_str.trim(), get_cwd(), &creds) {
        Ok(meta) => {
            screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
            screen.write_string("  File: ");
            screen.write_string(path_str.trim());
            screen.write_string("\n");
            screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
            screen.write_string("  ---------------------------------\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Inode: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, meta.ino as u32);

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Type: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            screen.write_string(meta.file_type.as_str());

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Size: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, meta.size as u32);
            screen.write_string(" bytes\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Blocks: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, meta.blocks as u32);

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Mode: 0o");
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            write_octal(screen, meta.mode);

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" | Uid: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, meta.uid);
            screen.write_string(" Gid: ");
            write_number(screen, meta.gid);
            screen.write_string("\n");
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn cmd_mount(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Active Mount Points:\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    crate::vfs::for_each_mount(|m| {
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("  [");
        write_number(screen, m.mount_id);
        screen.write_string("] ");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string(m.path_str());
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(" on ");
        screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
        screen.write_string(m.fs_name);
        screen.write_string("\n");
    });
}

fn cmd_df(screen: &mut Vga) {
    match crate::vfs::statfs("/") {
        Ok(st) => {
            screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
            screen.write_string("  Filesystem Disk Usage (/):\n");
            screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
            screen.write_string("  ---------------------------------\n");

            let used_blocks = st.total_blocks.saturating_sub(st.free_blocks);
            let total_kb = (st.total_blocks * st.block_size as u64) / 1024;
            let used_kb = (used_blocks * st.block_size as u64) / 1024;
            let free_kb = (st.free_blocks * st.block_size as u64) / 1024;

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Total: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, total_kb as u32);
            screen.write_string(" KB (");
            write_number(screen, st.total_blocks as u32);
            screen.write_string(" blocks)\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Used : ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, used_kb as u32);
            screen.write_string(" KB (");
            write_number(screen, used_blocks as u32);
            screen.write_string(" blocks)\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Free : ");
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            write_number(screen, free_kb as u32);
            screen.write_string(" KB (");
            write_number(screen, st.free_blocks as u32);
            screen.write_string(" blocks)\n");

            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string("  Inodes: ");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, st.total_inodes.saturating_sub(st.free_inodes));
            screen.write_string(" / ");
            write_number(screen, st.total_inodes);
            screen.write_string(" used\n");
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn print_tree_dir(screen: &mut Vga, path: &str, depth: usize) {
    if depth > 4 {
        return;
    }

    let creds = crate::vfs::Credentials::GUEST;
    let Ok(handle) = crate::vfs::open_dir(path, "/", &creds) else {
        return;
    };

    while let Ok(Some(entry)) = crate::vfs::read_dir(handle) {
        let Ok(name) = entry.name_str() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }

        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        for _ in 0..depth {
            screen.write_string("  | ");
        }
        screen.write_string("  +-- ");

        let is_dir = entry.file_type == crate::vfs::VfsFileType::Directory;
        if is_dir {
            screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
            screen.write_string(name);
            screen.write_string("/\n");

            let mut sub_path = [0u8; crate::vfs::MAX_PATH];
            let p_bytes = path.as_bytes();
            let n_bytes = name.as_bytes();
            let need_slash = !path.ends_with('/');
            let total = p_bytes.len() + if need_slash { 1 } else { 0 } + n_bytes.len();
            if total < crate::vfs::MAX_PATH {
                sub_path[..p_bytes.len()].copy_from_slice(p_bytes);
                let mut pos = p_bytes.len();
                if need_slash {
                    sub_path[pos] = b'/';
                    pos += 1;
                }
                sub_path[pos..pos + n_bytes.len()].copy_from_slice(n_bytes);
                if let Ok(sub_str) = core::str::from_utf8(&sub_path[..total]) {
                    print_tree_dir(screen, sub_str, depth + 1);
                }
            }
        } else {
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            screen.write_string(name);
            screen.write_string("\n");
        }
    }

    let _ = crate::vfs::close_dir(handle);
}

fn cmd_tree(screen: &mut Vga, args: Option<&[u8]>) {
    let target = match args {
        Some(a) => match core::str::from_utf8(a) {
            Ok(s) => s.trim(),
            Err(_) => {
                screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
                screen.write_string("  Invalid path encoding\n");
                return;
            }
        },
        None => get_cwd(),
    };

    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  Directory tree of ");
    screen.write_string(target);
    screen.write_string(":\n");

    print_tree_dir(screen, target, 0);
}

fn cmd_chmod(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: chmod <octal_mode> <path>\n");
        return;
    };
    let Some((mode_bytes, path_bytes)) = split_once_space(args) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: chmod <octal_mode> <path>\n");
        return;
    };
    let Ok(mode_str) = core::str::from_utf8(mode_bytes) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid mode format\n");
        return;
    };
    let Ok(path_str) = core::str::from_utf8(path_bytes) else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid path encoding\n");
        return;
    };

    let mode = match u16::from_str_radix(mode_str.trim().trim_start_matches("0o"), 8) {
        Ok(m) => m,
        Err(_) => {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Invalid octal mode (e.g. 755 or 644)\n");
            return;
        }
    };

    let creds = crate::vfs::Credentials::GUEST;
    match crate::vfs::chmod(path_str.trim(), mode, get_cwd(), &creds) {
        Ok(()) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Updated mode of '");
            screen.write_string(path_str.trim());
            screen.write_string("'\n");
        }
        Err(e) => print_vfs_error(screen, e),
    }
}

fn print_vfs_error(screen: &mut Vga, err: crate::vfs::VfsError) {
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string("  VFS error: ");
    match err {
        crate::vfs::VfsError::NotFound => screen.write_string("No such file or directory\n"),
        crate::vfs::VfsError::AlreadyExists => {
            screen.write_string("File or directory already exists\n")
        }
        crate::vfs::VfsError::NotADirectory => screen.write_string("Not a directory\n"),
        crate::vfs::VfsError::IsADirectory => screen.write_string("Is a directory\n"),
        crate::vfs::VfsError::DirectoryNotEmpty => screen.write_string("Directory not empty\n"),
        crate::vfs::VfsError::PermissionDenied => screen.write_string("Permission denied\n"),
        crate::vfs::VfsError::InvalidHandle => screen.write_string("Invalid file handle\n"),
        crate::vfs::VfsError::InvalidPath => screen.write_string("Invalid path\n"),
        crate::vfs::VfsError::NoSpace => screen.write_string("No space left on device\n"),
        crate::vfs::VfsError::IoError => screen.write_string("Storage I/O error\n"),
        crate::vfs::VfsError::ReadOnly => screen.write_string("Read-only filesystem\n"),
        crate::vfs::VfsError::BadSeek => screen.write_string("Invalid seek offset\n"),
        crate::vfs::VfsError::TooManyOpenFiles => screen.write_string("Too many open files\n"),
        crate::vfs::VfsError::NameTooLong => screen.write_string("Filename too long\n"),
        crate::vfs::VfsError::Corrupted => screen.write_string("Filesystem metadata corrupted\n"),
        crate::vfs::VfsError::NotMounted => screen.write_string("Filesystem not mounted\n"),
        crate::vfs::VfsError::Busy => screen.write_string("Resource busy\n"),
        crate::vfs::VfsError::InvalidArg => screen.write_string("Invalid argument\n"),
    }
}

fn write_octal(screen: &mut Vga, value: u16) {
    let d1 = ((value >> 6) & 0o7) as u8;
    let d2 = ((value >> 3) & 0o7) as u8;
    let d3 = (value & 0o7) as u8;
    screen.write_byte(b'0' + d1);
    screen.write_byte(b'0' + d2);
    screen.write_byte(b'0' + d3);
}

fn cmd_adrv(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        print_adrv_help(screen);
        return;
    };

    let (subcmd, rest) = split_command_args(args);
    if bytes_eq(subcmd, b"list") || bytes_eq(subcmd, b"ls") {
        cmd_adrv_list(screen);
    } else if bytes_eq(subcmd, b"load") {
        let Some(name) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: adrv load <file.adrv>\n");
            return;
        };
        cmd_adrv_load(screen, name);
    } else if bytes_eq(subcmd, b"unload") || bytes_eq(subcmd, b"rm") {
        let Some(name) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: adrv unload <file.adrv>\n");
            return;
        };
        cmd_adrv_unload(screen, name);
    } else if bytes_eq(subcmd, b"start") {
        let Some(name) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: adrv start <file.adrv>\n");
            return;
        };
        cmd_adrv_start(screen, name);
    } else if bytes_eq(subcmd, b"stop") {
        let Some(name) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: adrv stop <file.adrv>\n");
            return;
        };
        cmd_adrv_stop(screen, name);
    } else if bytes_eq(subcmd, b"info") {
        let Some(name) = rest else {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Usage: adrv info <file.adrv>\n");
            return;
        };
        cmd_adrv_info(screen, name);
    } else {
        print_adrv_help(screen);
    }
}

fn print_adrv_help(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  ADRV dynamic driver loader\n");
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string("  adrv list\n");
    screen.write_string("  adrv info <file.adrv>\n");
    screen.write_string("  adrv load <file.adrv>\n");
    screen.write_string("  adrv start <file.adrv>\n");
    screen.write_string("  adrv stop <file.adrv>\n");
    screen.write_string("  adrv unload <file.adrv>\n");
}

fn cmd_adrv_list(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  loaded .adrv drivers:\n");

    let mut count = 0u32;
    crate::adrv::for_each(|info| {
        count += 1;
        screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
        screen.write_string("  ");
        write_bytes(screen, &info.name[..info.name_len]);
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(" type=");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string(crate::adrv::type_name(info.driver_type));
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(" entry=");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        write_bytes(screen, &info.entry_name[..info.entry_name_len]);
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string(" payload=");
        write_number(screen, info.payload_len);
        screen.write_string(" state=");
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string(crate::adrv::state_name(info.state));
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string(" status=");
        write_hex32(screen, info.last_status);
        screen.write_string("\n");
    });

    if count == 0 {
        screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
        screen.write_string("  <none>\n");
    }
}

fn cmd_adrv_info(screen: &mut Vga, name: &[u8]) {
    match crate::fs::read(name) {
        Ok(data) => match crate::adrv::parse(data) {
            Ok(image) => {
                screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
                screen.write_string("  .adrv image:\n");
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string("  version ");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                write_number(screen, image.header.version as u32);
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" type ");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                screen.write_string(crate::adrv::type_name(image.header.driver_type));
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" entry ");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                write_bytes(screen, image.entry_name);
                screen.write_string("\n");

                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string("  payload ");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                write_number(screen, image.payload.len() as u32);
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" bytes flags=");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                write_hex32(screen, image.header.flags);
                screen.write_string("\n");
            }
            Err(err) => print_adrv_error(screen, err),
        },
        Err(err) => print_fs_error(screen, err),
    }
}

fn cmd_adrv_load(screen: &mut Vga, name: &[u8]) {
    match crate::fs::read(name) {
        Ok(data) => match crate::adrv::load_named(name, data) {
            Ok(info) => {
                screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
                screen.write_string("  Loaded ");
                write_bytes(screen, &info.name[..info.name_len]);
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" type=");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                screen.write_string(crate::adrv::type_name(info.driver_type));
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" entry=");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                write_bytes(screen, &info.entry_name[..info.entry_name_len]);
                screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
                screen.write_string(" state=");
                screen.set_color(ColorCode::new(Color::White, Color::Black));
                screen.write_string(crate::adrv::state_name(info.state));
                screen.write_string("\n");
            }
            Err(err) => print_adrv_error(screen, err),
        },
        Err(err) => print_fs_error(screen, err),
    }
}

fn cmd_adrv_start(screen: &mut Vga, name: &[u8]) {
    match crate::adrv::start(name) {
        Ok(info) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Started ");
            write_bytes(screen, &info.name[..info.name_len]);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" ABI=");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_number(screen, info.abi_version as u32);
            screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
            screen.write_string(" status=");
            screen.set_color(ColorCode::new(Color::White, Color::Black));
            write_hex32(screen, info.last_status);
            screen.write_string("\n");
        }
        Err(err) => print_adrv_error(screen, err),
    }
}

fn cmd_adrv_stop(screen: &mut Vga, name: &[u8]) {
    match crate::adrv::stop(name) {
        Ok(info) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Stopped ");
            write_bytes(screen, &info.name[..info.name_len]);
            screen.write_string("\n");
        }
        Err(err) => print_adrv_error(screen, err),
    }
}

fn cmd_adrv_unload(screen: &mut Vga, name: &[u8]) {
    match crate::adrv::unload(name) {
        Ok(()) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Unloaded ");
            write_bytes(screen, name);
            screen.write_string("\n");
        }
        Err(err) => print_adrv_error(screen, err),
    }
}

fn cmd_reboot() {
    // Triple fault reboot: load invalid IDT and trigger interrupt
    unsafe {
        let null_idt: [u8; 6] = [0; 6];
        core::arch::asm!(
            "lidt [{}]",
            "int3",
            in(reg) null_idt.as_ptr(),
            options(noreturn)
        );
    }
}

/// Compare two byte slices for equality
fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for i in 0..a.len() {
        if a[i] != b[i] {
            return false;
        }
    }
    true
}

/// Write a byte slice to VGA screen
fn write_bytes(screen: &mut Vga, data: &[u8]) {
    for &byte in data {
        if (0x20..=0x7E).contains(&byte) {
            screen.write_byte(byte);
        }
    }
}

fn split_once_space(input: &[u8]) -> Option<(&[u8], &[u8])> {
    for i in 0..input.len() {
        if input[i] == b' ' {
            let mut data_start = i + 1;
            while data_start < input.len() && input[data_start] == b' ' {
                data_start += 1;
            }
            if i > 0 && data_start < input.len() {
                return Some((&input[..i], &input[data_start..]));
            }
            return None;
        }
    }
    None
}

fn split_command_args(input: &[u8]) -> (&[u8], Option<&[u8]>) {
    let mut start = 0usize;
    while start < input.len() && input[start] == b' ' {
        start += 1;
    }
    let mut end = start;
    while end < input.len() && input[end] != b' ' {
        end += 1;
    }
    let mut rest_start = end;
    while rest_start < input.len() && input[rest_start] == b' ' {
        rest_start += 1;
    }
    let rest = if rest_start < input.len() {
        Some(&input[rest_start..])
    } else {
        None
    };
    (&input[start..end], rest)
}

fn parse_u8(input: &[u8]) -> Option<u8> {
    let mut value: u16 = 0;
    let mut valid = false;

    for &ch in input {
        if ch == b' ' {
            if valid {
                break;
            }
            continue;
        }
        if !ch.is_ascii_digit() {
            return None;
        }
        value = value * 10 + (ch - b'0') as u16;
        if value > u8::MAX as u16 {
            return None;
        }
        valid = true;
    }

    if valid {
        Some(value as u8)
    } else {
        None
    }
}

fn print_fs_error(screen: &mut Vga, err: crate::fs::FsError) {
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string("  FS error: ");
    match err {
        crate::fs::FsError::InvalidName => screen.write_string("invalid name"),
        crate::fs::FsError::NameTooLong => screen.write_string("name too long"),
        crate::fs::FsError::FileTooLarge => screen.write_string("file too large"),
        crate::fs::FsError::NotFound => screen.write_string("not found"),
        crate::fs::FsError::NoSpace => screen.write_string("no space"),
    }
    screen.write_string("\n");
}

fn print_adrv_error(screen: &mut Vga, err: crate::adrv::LoadError) {
    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string("  ADRV error: ");
    screen.write_string(crate::adrv::error_name(err));
    screen.write_string("\n");
}

/// Write a u32 number to screen
fn write_number(screen: &mut Vga, mut num: u32) {
    if num == 0 {
        screen.write_byte(b'0');
        return;
    }
    let mut buf: [u8; 10] = [0; 10];
    let mut len = 0;
    while num > 0 && len < 10 {
        buf[len] = b'0' + (num % 10) as u8;
        num /= 10;
        len += 1;
    }
    for i in (0..len).rev() {
        screen.write_byte(buf[i]);
    }
}

fn write_hex64(screen: &mut Vga, value: u64) {
    screen.write_string("0x");
    let mut started = false;
    for shift in [
        60u32, 56, 52, 48, 44, 40, 36, 32, 28, 24, 20, 16, 12, 8, 4, 0,
    ] {
        let nibble = ((value >> shift) & 0xF) as u8;
        if nibble != 0 || started || shift == 0 {
            started = true;
            screen.write_byte(if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + nibble - 10
            });
        }
    }
}

fn write_hex16(screen: &mut Vga, value: u16) {
    screen.write_string("0x");
    for shift in [12u32, 8, 4, 0] {
        let nibble = ((value >> shift) & 0xF) as u8;
        screen.write_byte(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

fn write_hex32(screen: &mut Vga, value: u32) {
    screen.write_string("0x");
    for shift in [28u32, 24, 20, 16, 12, 8, 4, 0] {
        let nibble = ((value >> shift) & 0xF) as u8;
        screen.write_byte(if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        });
    }
}

fn cmd_ps(screen: &mut Vga) {
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string("  PID   PPID  STATE      NAME\n");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string("  ---------------------------------\n");

    crate::vcl::for_each_process(|proc| {
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string("  ");
        write_number(screen, proc.pid.as_u32());
        let pid_str_len = if proc.pid.as_u32() >= 10 { 2 } else { 1 };
        for _ in 0..(6usize.saturating_sub(pid_str_len)) {
            screen.write_byte(b' ');
        }

        if let Some(ppid) = proc.ppid {
            write_number(screen, ppid.as_u32());
            let ppid_len = if ppid.as_u32() >= 10 { 2 } else { 1 };
            for _ in 0..(6usize.saturating_sub(ppid_len)) {
                screen.write_byte(b' ');
            }
        } else {
            screen.write_string("-     ");
        }

        let state_str = match proc.state {
            crate::vcl::ProcessState::Created => "Created   ",
            crate::vcl::ProcessState::Ready => "Ready     ",
            crate::vcl::ProcessState::Running => "Running   ",
            crate::vcl::ProcessState::Blocked => "Blocked   ",
            crate::vcl::ProcessState::Zombie => "Zombie    ",
            crate::vcl::ProcessState::Terminated => "Terminated",
        };
        let state_color = match proc.state {
            crate::vcl::ProcessState::Running => Color::LightGreen,
            crate::vcl::ProcessState::Ready => Color::Cyan,
            crate::vcl::ProcessState::Blocked => Color::LightGray,
            crate::vcl::ProcessState::Zombie => Color::LightRed,
            _ => Color::DarkGray,
        };
        screen.set_color(ColorCode::new(state_color, Color::Black));
        screen.write_string(state_str);
        screen.write_byte(b' ');

        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
        screen.write_string(proc.name_str());
        screen.write_string("\n");
    });
}

fn cmd_proc(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: proc <pid>\n");
        return;
    };

    let Ok(arg_str) = core::str::from_utf8(args) else {
        return;
    };
    let trimmed = arg_str.trim();
    let Ok(pid_val) = trimmed.parse::<u64>() else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid PID\n");
        return;
    };

    let target_pid = crate::vcl::ProcessId::new(pid_val);
    let res = crate::vcl::with_process(target_pid, |proc| {
        screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
        screen.write_string("  Process Details:\n");
        screen.set_color(ColorCode::new(Color::LightGray, Color::Black));

        screen.write_string("    PID:        ");
        write_number(screen, proc.pid.as_u32());
        screen.write_string("\n    PPID:       ");
        if let Some(ppid) = proc.ppid {
            write_number(screen, ppid.as_u32());
        } else {
            screen.write_string("None");
        }
        screen.write_string("\n    Name:       ");
        screen.write_string(proc.name_str());
        screen.write_string("\n    State:      ");
        match proc.state {
            crate::vcl::ProcessState::Created => screen.write_string("Created\n"),
            crate::vcl::ProcessState::Ready => screen.write_string("Ready\n"),
            crate::vcl::ProcessState::Running => screen.write_string("Running\n"),
            crate::vcl::ProcessState::Blocked => screen.write_string("Blocked\n"),
            crate::vcl::ProcessState::Zombie => screen.write_string("Zombie\n"),
            crate::vcl::ProcessState::Terminated => screen.write_string("Terminated\n"),
        }
        screen.write_string("    CWD:        ");
        screen.write_string(proc.cwd_str());
        screen.write_string("\n    Heap Break: ");
        write_hex64(screen, proc.heap_brk);
        screen.write_string("\n    Open FDs:   ");
        write_number(screen, proc.fd_table.open_count() as u32);
        screen.write_string("\n");
    });

    if res.is_err() {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Process not found: ");
        write_number(screen, pid_val as u32);
        screen.write_string("\n");
    }
}

fn cmd_kill(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: kill <pid>\n");
        return;
    };

    let Ok(arg_str) = core::str::from_utf8(args) else {
        return;
    };
    let trimmed = arg_str.trim();
    let Ok(pid_val) = trimmed.parse::<u64>() else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Invalid PID\n");
        return;
    };

    if pid_val == 1 {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Cannot kill init/shell process (PID 1)\n");
        return;
    }

    let target_pid = crate::vcl::ProcessId::new(pid_val);
    match crate::vcl::exit_process(target_pid, -9) {
        Ok(_) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Terminated process PID ");
            write_number(screen, pid_val as u32);
            screen.write_string("\n");
        }
        Err(_) => {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Process not found: ");
            write_number(screen, pid_val as u32);
            screen.write_string("\n");
        }
    }
}

fn cmd_spawn(screen: &mut Vga, args: Option<&[u8]>) {
    let Some(args) = args else {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: spawn <binary_path>\n");
        return;
    };

    let Ok(arg_str) = core::str::from_utf8(args) else {
        return;
    };
    let trimmed = arg_str.trim();
    if trimmed.is_empty() {
        screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
        screen.write_string("  Usage: spawn <binary_path>\n");
        return;
    }

    match crate::vcl::spawn_from_vfs(trimmed, &[trimmed], &[]) {
        Ok(pid) => {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_string("  Spawned process '");
            screen.write_string(trimmed);
            screen.write_string("' with PID ");
            write_number(screen, pid.as_u32());
            screen.write_string("\n");
        }
        Err(_) => {
            screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
            screen.write_string("  Failed to spawn executable: ");
            screen.write_string(trimmed);
            screen.write_string("\n");
        }
    }
}
