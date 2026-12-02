use crate::vga::{Color, ColorCode, Vga};

// Simple tick counter for uptime (incremented in main poll loop)
static mut TICK_COUNT: u32 = 0;
static mut POLL_COUNT: u32 = 0;

/// Increment tick counter (called from shell poll loop)
pub fn tick() {
    unsafe {
        TICK_COUNT = TICK_COUNT.wrapping_add(1);
        POLL_COUNT = POLL_COUNT.wrapping_add(1);
    }
}

/// Get current tick count
fn get_ticks() -> u32 {
    unsafe { TICK_COUNT }
}

/// Get poll count (proxy for CPU activity)
fn get_polls() -> u32 {
    unsafe { POLL_COUNT }
}

/// Reset poll counter
fn reset_polls() {
    unsafe {
        POLL_COUNT = 0;
    }
}

/// Run the ATask system monitor (full-screen TUI)
pub fn run(screen: &mut Vga) {
    let mut refresh_counter: u32 = 0;
    let mut cpu_bars: [u8; 20] = [5; 20]; // History of "CPU activity"
    let mut bar_idx: usize = 0;

    // Initial draw
    draw_frame(screen);
    draw_memory_section(screen);

    loop {
        // Check keyboard via interrupt-driven buffer
        if let Some(b'q' | 0x1B) = crate::keyboard::read_key() {
            return;
        }

        // Update every ~50000 iterations (rough timing without PIT)
        refresh_counter = refresh_counter.wrapping_add(1);
        if refresh_counter.is_multiple_of(50000) {
            // Calculate "CPU activity" based on poll speed
            let polls = get_polls();
            reset_polls();

            // Normalize to 0-20 range for bar graph
            let activity = if polls > 100000 {
                20u8
            } else if polls > 50000 {
                ((polls / 5000) as u8).min(20)
            } else {
                ((polls / 3000) as u8).clamp(1, 20)
            };

            cpu_bars[bar_idx] = activity;
            bar_idx = (bar_idx + 1) % 20;

            draw_cpu_section(screen, &cpu_bars, bar_idx);
            draw_memory_section(screen);
            draw_uptime(screen, refresh_counter);
            draw_processes(screen, refresh_counter);
        }

        tick();
    }
}

/// Draw the main frame / borders
fn draw_frame(screen: &mut Vga) {
    screen.clear();

    // Title bar
    screen.set_color(ColorCode::new(Color::Black, Color::Cyan));
    screen.fill_rect(0, 0, 80, 1, b' ');
    screen.write_string_at(2, 0, "ATask - VeyOS System Monitor");
    screen.write_string_at(60, 0, "Press Q to exit");

    // Box borders using ASCII
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));

    // CPU box (left top) - rows 2-11, cols 0-39
    draw_box(screen, 0, 2, 40, 10, "CPU");

    // Memory box (right top) - rows 2-11, cols 40-79
    draw_box(screen, 40, 2, 40, 10, "Memory");

    // Processes box (bottom) - rows 12-22, cols 0-79
    draw_box(screen, 0, 12, 80, 11, "System Info");

    // Status bar
    screen.set_color(ColorCode::new(Color::Black, Color::DarkGray));
    screen.fill_rect(0, 24, 80, 1, b' ');
    screen.set_color(ColorCode::new(Color::White, Color::DarkGray));
    screen.write_string_at(2, 24, "VeyOS v0.1.0");
    screen.set_color(ColorCode::new(Color::Yellow, Color::DarkGray));
    screen.write_string_at(55, 24, "Welcome to VeyOS.");
}

/// Draw a box with title
fn draw_box(screen: &mut Vga, x: usize, y: usize, w: usize, h: usize, title: &str) {
    screen.set_color(ColorCode::new(Color::Cyan, Color::Black));

    // Top border
    screen.write_at(x, y, b'+');
    for i in 1..w - 1 {
        screen.write_at(x + i, y, b'-');
    }
    screen.write_at(x + w - 1, y, b'+');

    // Title
    if !title.is_empty() {
        screen.write_at(x + 2, y, b'[');
        screen.set_color(ColorCode::new(Color::White, Color::Black));
        screen.write_string_at(x + 3, y, title);
        screen.set_color(ColorCode::new(Color::Cyan, Color::Black));
        screen.write_at(x + 3 + title.len(), y, b']');
    }

    // Side borders
    for row in 1..h - 1 {
        screen.write_at(x, y + row, b'|');
        screen.write_at(x + w - 1, y + row, b'|');
    }

    // Bottom border
    screen.write_at(x, y + h - 1, b'+');
    for i in 1..w - 1 {
        screen.write_at(x + i, y + h - 1, b'-');
    }
    screen.write_at(x + w - 1, y + h - 1, b'+');
}

/// Draw CPU section with bar graph
fn draw_cpu_section(screen: &mut Vga, bars: &[u8; 20], current_idx: usize) {
    let x = 2;
    let y = 4;

    // Clear CPU area
    screen.set_color(ColorCode::new(Color::Black, Color::Black));
    for row in 0..6 {
        for col in x..38 {
            screen.write_at(col, y + row, b' ');
        }
    }

    // Draw bar graph (6 rows high, 20 bars wide)
    for i in 0..20 {
        let bar_i = (current_idx + i) % 20;
        let height = bars[bar_i] as usize;
        let bar_height = (height * 6) / 20; // Scale to 6 rows

        for row in 0..6 {
            let draw_row = 5 - row; // Bottom to top
            if row < bar_height {
                // Color based on height
                let color = if row >= 4 {
                    Color::LightRed
                } else if row >= 2 {
                    Color::Yellow
                } else {
                    Color::LightGreen
                };
                screen.set_color(ColorCode::new(color, Color::Black));
                screen.write_at(x + i + 2, y + draw_row, b'|');
            }
        }
    }

    // CPU label
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string_at(x, y + 6, "cpu0");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 5, y + 6, "[polling]");

    // Activity percentage (fake but fun)
    let last_bar = bars[(current_idx + 19) % 20] as u32;
    let pct = (last_bar * 100) / 20;
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(x + 26, y + 6, "     "); // clear
    screen.write_string_at(x + 26, y + 6, "");
    write_number_at(screen, x + 26, y + 6, pct);
    screen.write_at(x + 29, y + 6, b'%');
}

/// Draw memory section
fn draw_memory_section(screen: &mut Vga) {
    let x = 42;
    let y = 4;

    // Memory bar
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string_at(x, y, "Kernel:  ");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));

    // Fake memory bar showing kernel usage
    screen.write_at(x + 9, y, b'[');
    for i in 0..24 {
        if i < 6 {
            screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
            screen.write_at(x + 10 + i, y, b'#');
        } else {
            screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
            screen.write_at(x + 10 + i, y, b'-');
        }
    }
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_at(x + 34, y, b']');

    // Memory details
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string_at(x, y + 2, "Layout:");

    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string_at(x + 2, y + 3, "0x00000");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 9, y + 3, " IVT + BDA");

    screen.set_color(ColorCode::new(Color::Cyan, Color::Black));
    screen.write_string_at(x + 2, y + 4, "0x07C00");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 9, y + 4, " Bootloader");

    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string_at(x + 2, y + 5, "0x10000");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 9, y + 5, " Kernel");

    screen.set_color(ColorCode::new(Color::LightRed, Color::Black));
    screen.write_string_at(x + 2, y + 6, "0x90000");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 9, y + 6, " Stack");

    screen.set_color(ColorCode::new(Color::Pink, Color::Black));
    screen.write_string_at(x + 2, y + 7, "0xB8000");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 9, y + 7, " VGA Buffer");
}

/// Draw uptime and process info
fn draw_uptime(screen: &mut Vga, counter: u32) {
    let x = 2;
    let y = 14;

    // Approximate seconds (very rough without PIT)
    let approx_sec = counter / 50000;
    let hours = approx_sec / 3600;
    let minutes = (approx_sec % 3600) / 60;
    let seconds = approx_sec % 60;

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string_at(x, y, "Uptime:    ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    // Clear old value
    screen.write_string_at(x + 11, y, "            ");
    write_number_at(screen, x + 11, y, hours);
    screen.write_at(x + 14, y, b'h');
    write_number_at(screen, x + 16, y, minutes);
    screen.write_at(x + 19, y, b'm');
    write_number_at(screen, x + 21, y, seconds);
    screen.write_at(x + 24, y, b's');

    // Ticks
    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string_at(x, y + 1, "Ticks:     ");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string_at(x + 11, y + 1, "            ");
    write_number_at(screen, x + 11, y + 1, get_ticks());
}

/// Draw system info / fake process list
fn draw_processes(screen: &mut Vga, counter: u32) {
    let x = 2;
    let y = 17;

    // Header
    screen.set_color(ColorCode::new(Color::Cyan, Color::Black));
    screen.write_string_at(x, y, "PID  NAME              STATE     CPU");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.hline(x, y + 1, 36, b'-');

    // Kernel process
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(x, y + 2, " 0");
    screen.set_color(ColorCode::new(Color::LightGreen, Color::Black));
    screen.write_string_at(x + 5, y + 2, "kernel");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string_at(x + 23, y + 2, "running  ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    // Fake varying CPU
    let cpu_k = ((counter / 50000) % 5) + 1;
    screen.write_string_at(x + 33, y + 2, "   ");
    write_number_at(screen, x + 33, y + 2, cpu_k);
    screen.write_at(x + 36, y + 2, b'%');

    // Shell process
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(x, y + 3, " 1");
    screen.set_color(ColorCode::new(Color::LightCyan, Color::Black));
    screen.write_string_at(x + 5, y + 3, "shell");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(x + 23, y + 3, "suspended");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(x + 33, y + 3, "  0%");

    // ATask process
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(x, y + 4, " 2");
    screen.set_color(ColorCode::new(Color::Pink, Color::Black));
    screen.write_string_at(x + 5, y + 4, "atask");
    screen.set_color(ColorCode::new(Color::Yellow, Color::Black));
    screen.write_string_at(x + 23, y + 4, "running  ");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    let cpu_a = ((counter / 50000) % 3) + 2;
    screen.write_string_at(x + 33, y + 4, "   ");
    write_number_at(screen, x + 33, y + 4, cpu_a);
    screen.write_at(x + 36, y + 4, b'%');

    // Right side info
    let rx = 42;

    screen.set_color(ColorCode::new(Color::LightGray, Color::Black));
    screen.write_string_at(rx, y, "Kernel Info:");
    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.hline(rx, y + 1, 36, b'-');

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(rx, y + 2, "Version:");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(rx + 13, y + 2, "0.1.0");

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(rx, y + 3, "Arch:");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(rx + 13, y + 3, "i686 (32-bit)");

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(rx, y + 4, "Mode:");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(rx + 13, y + 4, "Protected Mode");

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(rx, y + 5, "Keyboard:");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(rx + 13, y + 5, "PS/2 Polling");

    screen.set_color(ColorCode::new(Color::DarkGray, Color::Black));
    screen.write_string_at(rx, y + 6, "Display:");
    screen.set_color(ColorCode::new(Color::White, Color::Black));
    screen.write_string_at(rx + 13, y + 6, "VGA 80x25");
}

/// Write a u32 number at specific position
fn write_number_at(screen: &mut Vga, x: usize, y: usize, mut num: u32) {
    if num == 0 {
        screen.write_at(x, y, b'0');
        return;
    }

    let mut buf: [u8; 10] = [0; 10];
    let mut len = 0;

    while num > 0 && len < 10 {
        buf[len] = b'0' + (num % 10) as u8;
        num /= 10;
        len += 1;
    }

    // Write in reverse (most significant first)
    for i in 0..len {
        screen.write_at(x + i, y, buf[len - 1 - i]);
    }
}
