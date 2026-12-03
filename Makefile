# ============================================================================
# VeyOS - Build System
# ============================================================================
# Usage:
#   make          - Build everything
#   make run      - Build and run in QEMU
#   make debug    - Build and run in QEMU with GDB server
#   make clean    - Clean all build artifacts
# ============================================================================

# Tools
ASM      = nasm
OBJCOPY  = objcopy
QEMU     = qemu-system-x86_64

# Paths
BOOT_SRC   = bootloader/boot.asm
KERN_DIR   = kernel
UEFI_DIR   = uefi_loader
BUILD      = build
TOOLS      = tools
DRIVER_BUILD = $(BUILD)/drivers

# Outputs
BOOT_BIN   = $(BUILD)/boot.bin
KERNEL_ELF = $(KERN_DIR)/target/x86_64-veyos/release/veyos-kernel
KERNEL_BIN = $(BUILD)/kernel.bin
OS_IMG     = $(BUILD)/veyos.img
ISO        = $(BUILD)/veyos.iso
UEFI_EFI   = $(UEFI_DIR)/target/x86_64-unknown-uefi/release/uefi-loader.efi
DEMO_ADRV  = $(DRIVER_BUILD)/demo.adrv
STAGE2_BIN = $(BUILD)/stage2.bin

# Rust build flags
# Prepend ~/.cargo/bin to PATH so the rustup proxy finds nightly rustc
# (Arch Linux ships /usr/bin/cargo as stable which ignores rust-toolchain.toml).
export PATH := $(HOME)/.cargo/bin:$(PATH)
CARGO_FLAGS = --target x86_64-veyos.json --release
# Explicitly opt in only for disposable diagnostic media.
KERNEL_FEATURES ?=
ifneq ($(strip $(KERNEL_FEATURES)),)
CARGO_FLAGS += --features $(KERNEL_FEATURES)
endif
export RUSTFLAGS = -C link-arg=-Tlinker.ld -C link-arg=-n -C link-arg=--gc-sections

# ============================================================================
# Targets
# ============================================================================

.PHONY: all run run-uefi run-sata run-uefi-sata run-g1-bios run-g1-uefi g1-qemu-test g31-qemu-test g02-qemu-test m17-host-tests m17-diagnostic-build m17-qemu-persistence m18-host-tests m18-diagnostic-build m18-qemu-persistence m18-qemu-crash-replay m19-host-tests m19-build m19-qemu-matrix m19.1-host-tests m19.1-build m19.1-qemu-test m19.1-m18-crash-replay m19.2-a1-host-tests m19.2-a1-full-host-tests m19.2-a1-build m19.2-a1-size-test m19.2-a1-boot-matrix m19.2-a1-rejection-tests m19.2-a1-m16-regression m19.2-a1-smp-regressions m19.2-a1-g31-smoke m19.2-a1-m18-replay m19.2-a1-uefi-qemu-matrix uefi-allocation-host-tests debug clean kernel uefi drivers userland iso flash FORCE

all: $(OS_IMG)
	@echo ""
	@echo "  =========================================="
	@echo "  VeyOS built successfully!"
	@echo "  Image: $(OS_IMG)"
	@echo "  =========================================="
	@echo ""

# ---- Build OS disk image ----
$(OS_IMG): $(BOOT_BIN) $(STAGE2_BIN) $(KERNEL_BIN)
	@echo "[IMG ] Creating disk image..."
	@python3 tools/package_bios.py --boot $(BOOT_BIN) --stage2 $(STAGE2_BIN) \
		--kernel $(KERNEL_BIN) --kernel-elf $(KERNEL_ELF) --output $(OS_IMG)

# ---- Assemble bootloader ----
$(BOOT_BIN): $(BOOT_SRC) | $(BUILD)
	@echo "[ASM ] Assembling bootloader..."
	$(ASM) -f bin $(BOOT_SRC) -o $(BOOT_BIN)

$(STAGE2_BIN): bootloader/stage2.asm | $(BUILD)
	@echo "[ASM ] Assembling BIOS stage 2..."
	$(ASM) -f bin $< -o $@

# ---- Build Userland Binaries ----
userland:
	@echo "[USER] Building userland applications..."
	@make -C userland/hello
	@make -C userland/sched_test
	@make -C userland/compat_test
	@make -C userland/isolation_test

# ---- Build Rust kernel ----
$(KERNEL_BIN): userland FORCE | $(BUILD)
	@echo "[RUST] Building kernel..."
	cd $(KERN_DIR) && cargo build $(CARGO_FLAGS)
	@echo "[COPY] Extracting flat binary from ELF..."
	$(OBJCOPY) -O binary $(KERNEL_ELF) $(KERNEL_BIN)
	@python3 tools/package_bios.py --kernel $(KERNEL_BIN) --kernel-elf $(KERNEL_ELF) --validate-kernel

FORCE:

kernel: $(KERNEL_BIN)

uefi:
	@echo "[UEFI] Building UEFI bootloader..."
	cd $(UEFI_DIR) && RUSTFLAGS="" cargo build -Z build-std=core --release

drivers: $(DEMO_ADRV)

$(DEMO_ADRV): $(TOOLS)/mkadrv.py | $(BUILD)
	@echo "[ADRV] Building demo driver..."
	@python3 $(TOOLS)/mkadrv.py --type usb --entry demo_init --flags 0x1 $(DEMO_ADRV)

# ---- Create build dir ----
$(BUILD):
	@mkdir -p $(BUILD)

# ---- AHCI Test Disk ----
TEST_DISK = $(BUILD)/test-disk.img
$(TEST_DISK): | $(BUILD)
	@echo "[DISK] Creating 64MB AHCI test disk image..."
	@qemu-img create -f raw $(TEST_DISK) 64M > /dev/null

# ---- Run in QEMU (Default / BIOS) ----
run: $(OS_IMG)
	@echo "[QEMU] Launching VeyOS..."
	$(QEMU) -drive format=raw,file=$(OS_IMG),index=0,media=disk -m 128M -monitor stdio

# ---- Run in QEMU with AHCI SATA Disk (BIOS) ----
run-sata: $(OS_IMG) $(TEST_DISK)
	@echo "[QEMU] Launching VeyOS with AHCI SATA controller..."
	$(QEMU) -drive format=raw,file=$(OS_IMG),index=0,media=disk \
		-device ich9-ahci,id=ahci \
		-drive id=sata0,file=$(TEST_DISK),if=none,format=raw \
		-device ide-hd,drive=sata0,bus=ahci.0 \
		-m 128M -monitor stdio

# ---- Run ISO in QEMU with UEFI (combined OVMF or split CODE/VARS) ----
run-uefi: iso
	@echo "[QEMU] Launching VeyOS ISO with UEFI (OVMF)..."
	python3 tools/ci/qemu_uefi.py --label run-uefi -- $(QEMU) \
		-boot order=d \
		-cdrom $(ISO) \
		-m 128M \
		-monitor stdio

# ---- Run ISO in QEMU with UEFI and AHCI SATA Disk ----
run-uefi-sata: iso $(TEST_DISK)
	@echo "[QEMU] Launching VeyOS ISO with UEFI and AHCI SATA..."
	python3 tools/ci/qemu_uefi.py --label run-uefi-sata -- $(QEMU) \
		-boot order=d \
		-cdrom $(ISO) \
		-device ich9-ahci,id=ahci \
		-drive id=sata0,file=$(TEST_DISK),if=none,format=raw \
		-device ide-hd,drive=sata0,bus=ahci.0 \
		-m 128M \
		-monitor stdio

# ---- Opt-in G1 VirtIO-GPU 2D diagnostics ----
run-g1-bios: $(OS_IMG)
	@echo "[QEMU] BIOS with modern VirtIO-GPU 2D..."
	$(QEMU) -drive format=raw,file=$(OS_IMG),index=0,media=disk,snapshot=on \
		-device virtio-gpu-pci,disable-legacy=on,xres=1280,yres=720 -m 128M -monitor stdio

run-g1-uefi: kernel uefi drivers
	@bash graphics-g1-artifacts/build-iso.sh
	@echo "[QEMU] UEFI with modern VirtIO-GPU 2D..."
	python3 tools/ci/qemu_uefi.py --label run-g1-uefi -- $(QEMU) -boot order=d -cdrom graphics-g1-artifacts/iso/veyos.iso \
		-device virtio-gpu-pci,disable-legacy=on,xres=1280,yres=720 -m 128M -monitor stdio

g1-qemu-test: all uefi drivers
	@bash graphics-g1-artifacts/build-iso.sh
	@python3 graphics-g1-artifacts/smoke.py

g31-qemu-test: all uefi drivers
	@bash graphics-g3.1-artifacts/build-iso.sh
	@timeout 600 python3 graphics-g3.1-artifacts/smoke.py

# G0.2 keyboard, framebuffer, and scrollback QEMU matrix.
g02-qemu-test: all iso
	@timeout 900 python3 graphics-g0.2-artifacts/smoke.py --smp-matrix --kvm

m17-host-tests:
	@bash milestone17-artifacts/run-host-tests.sh

# Explicit opt-in diagnostic kernel; its formatter additionally requires a
# new blank QEMU image and the disposable fw_cfg capability token.
m17-diagnostic-build:
	@$(MAKE) KERNEL_FEATURES=m16-vdfs-persistence-test all uefi drivers
	@bash milestone17-artifacts/build-iso.sh

m17-qemu-persistence: m17-diagnostic-build
	@timeout 240 python3 milestone17-artifacts/persistence-test.py

# Journaled VDFS v2 is formatted only on fresh disposable diagnostic images.
m18-host-tests:
	@bash milestone18-artifacts/run-host-tests.sh

m18-diagnostic-build:
	@$(MAKE) KERNEL_FEATURES=m18-vdfs-journal-test all uefi drivers
	@bash milestone18-artifacts/build-iso.sh

m18-qemu-persistence: m18-diagnostic-build
	@timeout 480 python3 milestone18-artifacts/persistence-test.py

m18-qemu-crash-replay: m18-diagnostic-build
	@timeout 300 python3 milestone18-artifacts/crash-replay-test.py

# M19 uses only private disposable images under milestone19.0-artifacts/.
m19-host-tests:
	@rustc --edition=2021 --test tools/madt_host_tests.rs -o /tmp/veyos-m19-madt-tests
	@/tmp/veyos-m19-madt-tests
	@rustc --edition=2021 --test tools/rsdp_host_tests.rs -o /tmp/veyos-m19-rsdp-tests
	@/tmp/veyos-m19-rsdp-tests
	@rustc --edition=2021 --test tools/smp_layout_host_tests.rs -o /tmp/veyos-m19-layout-tests
	@/tmp/veyos-m19-layout-tests

m19-build: kernel uefi drivers
	@python3 milestone19.0-artifacts/build.py

m19-qemu-matrix: m19-build m19-host-tests
	@timeout 360 python3 milestone19.0-artifacts/qemu_matrix.py

# M19.1 uses a size-focused release profile and packages only into private media.
m19.1-host-tests:
	@rustc --edition=2021 --test tools/smp_queue_host_tests.rs -o /tmp/veyos-m19.1-queue-tests
	@timeout 20 /tmp/veyos-m19.1-queue-tests
	@$(MAKE) m19-host-tests
	@bash milestone19.1-artifacts/run-host-tests.sh

m19.1-build:
	@$(MAKE) kernel uefi drivers
	@python3 milestone19.1-artifacts/build.py

m19.1-qemu-test: m19.1-build m19.1-host-tests
	@timeout 900 python3 milestone19.1-artifacts/qemu_matrix.py

# Re-run the M18 abrupt durable-commit replay using private M19.1 media only.
m19.1-m18-crash-replay:
	@timeout 300 python3 milestone19.1-artifacts/run_m18_crash_replay.py

# M19.2-A.1 uses a private 16 MiB-capable BIOS stage2 and isolated media.
m19.2-a1-host-tests:
	@PYTHONPATH=tools python3 -m unittest tools/test_bios_loader.py

m19.2-a1-full-host-tests:
	@timeout 600 bash milestone19.2-a1-artifacts/run-host-tests.sh

m19.2-a1-build: userland
	@cd kernel && CARGO_TARGET_DIR=/tmp/veyos-m19.2-a1-target cargo +nightly build --target x86_64-veyos.json --release
	@cd uefi_loader && RUSTFLAGS="" cargo build -Z build-std=core --release
	@python3 milestone19.2-a1-artifacts/build_media.py --kernel-elf /tmp/veyos-m19.2-a1-target/x86_64-veyos/release/veyos-kernel

m19.2-a1-size-test: m19.2-a1-build
	@timeout 900 python3 milestone19.2-a1-artifacts/size_matrix.py

m19.2-a1-boot-matrix: m19.2-a1-build m19.2-a1-host-tests
	@timeout 900 python3 milestone19.2-a1-artifacts/boot_matrix.py

m19.2-a1-rejection-tests: m19.2-a1-build
	@timeout 90 python3 milestone19.2-a1-artifacts/loader_rejection_tests.py

m19.2-a1-m16-regression: m19.2-a1-build
	@timeout 900 python3 milestone19.2-a1-artifacts/m16-regression/verify-regression.py

m19.2-a1-smp-regressions: m19.2-a1-build
	@timeout 900 python3 milestone19.2-a1-artifacts/run_smp_tcg_matrix.py
	@timeout 900 python3 milestone19.2-a1-artifacts/run_smp_kvm_matrix.py

m19.2-a1-g31-smoke: m19.2-a1-build
	@timeout 300 python3 milestone19.2-a1-artifacts/g31/smoke-bounded-extended.py

m19.2-a1-m18-replay:
	@cd kernel && CARGO_TARGET_DIR=/tmp/veyos-m19.2-a1-m18-target cargo +nightly build --target x86_64-veyos.json --release --features m18-vdfs-journal-test
	@python3 milestone19.2-a1-artifacts/build_media.py --kernel-elf /tmp/veyos-m19.2-a1-m18-target/x86_64-veyos/release/veyos-kernel --out-dir milestone19.2-a1-artifacts/m18-crash/media
	@timeout 270 python3 milestone19.2-a1-artifacts/run_m18_replay.py

# UEFI allocation portability regression; artifacts stay in a dedicated subdirectory.
m19.2-a1-uefi-qemu-matrix: m19.2-a1-build
	@timeout 900 python3 milestone19.2-a1-artifacts/uefi-loader-fix/boot_matrix.py

uefi-allocation-host-tests:
	@rustc --edition=2021 --test tools/uefi_alloc_host_tests.rs -o /tmp/veyos-uefi-allocation-tests
	@/tmp/veyos-uefi-allocation-tests

# ---- Run with GDB debug server ----
debug: $(OS_IMG)
	@echo "[QEMU] Launching VeyOS with GDB server on :1234..."
	$(QEMU) -drive format=raw,file=$(OS_IMG),index=0,media=disk -m 128M -s -S -monitor stdio

# ---- Build UEFI-bootable ISO (Ventoy-compatible) ----
# Requires: sudo pacman -S xorriso mtools
#
# Layout:
#   efi.img  (FAT32)
#     EFI/BOOT/BOOTX64.EFI   ← UEFI loader (uefi_loader crate)
#     kernel.elf              ← kernel ELF (loaded by UEFI loader)
#
#   veyos.iso  (ISO 9660 + El Torito EFI boot)
#     EFI/BOOT/efi.img        ← El Torito boot image
#
# Boot flow: Ventoy UEFI → mounts ISO → El Torito EFI entry → efi.img →
#            BOOTX64.EFI → loads kernel.elf → ExitBootServices → _start
iso: kernel uefi drivers
	@echo "[ISO ] Building UEFI ISO..."
	@rm -rf $(BUILD)/isoroot $(BUILD)/efi.img
	@mkdir -p $(BUILD)/isoroot/EFI/BOOT $(BUILD)/isoroot/drivers

	@echo "[ISO ] Creating EFI system partition image..."
	@dd if=/dev/zero of=$(BUILD)/efi.img bs=1M count=32 2>/dev/null
	@mkfs.fat -n VEYOS $(BUILD)/efi.img
	@mmd  -i $(BUILD)/efi.img ::/EFI ::/EFI/BOOT ::/drivers
	@mcopy -i $(BUILD)/efi.img $(UEFI_EFI) ::/EFI/BOOT/BOOTX64.EFI
	@mcopy -i $(BUILD)/efi.img $(KERNEL_ELF) ::/kernel.elf
	@mcopy -i $(BUILD)/efi.img $(DEMO_ADRV) ::/drivers/demo.adrv

	@cp $(BUILD)/efi.img $(BUILD)/isoroot/EFI/BOOT/efi.img
	@cp $(UEFI_EFI) $(BUILD)/isoroot/EFI/BOOT/BOOTX64.EFI
	@cp $(KERNEL_ELF) $(BUILD)/isoroot/kernel.elf
	@cp $(DEMO_ADRV) $(BUILD)/isoroot/drivers/demo.adrv

	@echo "[ISO ] Building ISO with El Torito EFI boot..."
	@xorriso -as mkisofs \
		-iso-level 3 \
		-full-iso9660-filenames \
		-o $(ISO) \
		-e EFI/BOOT/efi.img \
		-no-emul-boot \
		$(BUILD)/isoroot 2>/dev/null
	@echo ""
	@echo "  [ISO ] Done: $(ISO)"
	@echo "  [ADRV] Demo: $(DEMO_ADRV)"
	@echo "  [ISO ] Copy to Ventoy USB:"
	@echo "         cp $(ISO) /path/to/ventoy/"
	@echo ""

# ---- Flash to USB (real hardware) ----
# Usage: make flash DRIVE=/dev/sdX   (tìm drive: lsblk)
flash: $(OS_IMG)
	@if [ -z "$(DRIVE)" ]; then \
		echo "Usage: make flash DRIVE=/dev/sdX"; \
		echo "Tim drive voi: lsblk"; \
		exit 1; \
	fi
	@echo "[FLASH] Ghi VeyOS vao $(DRIVE) ..."
	sudo dd if=$(OS_IMG) of=$(DRIVE) bs=512 conv=notrunc status=progress
	sudo sync
	@echo "[FLASH] Xong. Boot tu $(DRIVE) voi Legacy/CSM mode."

# ---- Clean ----
clean:
	@echo "[CLN ] Cleaning build artifacts..."
	rm -rf $(BUILD)
	cd $(KERN_DIR) && cargo clean
	@echo "[CLN ] Done."
