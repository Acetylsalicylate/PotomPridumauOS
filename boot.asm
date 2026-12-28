bits 32

MB2_MAGIC    equ 0xE85250D6
MB2_ARCH     equ 0                  ; 0 = i386 protected mode
MB2_LEN      equ header_end - header_start
MB2_CHECKSUM equ 0x100000000 - (MB2_MAGIC + MB2_ARCH + MB2_LEN)

section .multiboot2 align=8
header_start:
    dd MB2_MAGIC
    dd MB2_ARCH
    dd MB2_LEN
    dd MB2_CHECKSUM

    ; Request ACPI RSDP tags so the kernel can discover local APIC processors.
    dw 1
    dw 1                            ; optional, so systems without ACPI can still boot
    dd 16
    dd 14
    dd 15

    ; Advertise support for a bootloader-provided framebuffer.
    dw 5
    dw 1                            ; optional for text-mode boots
    dd 20
    dd 800, 600, 32
    align 8, db 0

    ; nessesary ending tag
    dw 0                            ; type = 0
    dw 0                            ; flags = 0
    dd 8                            ; size = 8
header_end:

section .bss
align 4096
pml4_table:
    resb 4096
pdpt_table:
    resb 4096
pd_table:
    resb 4096
stack_bottom:
    resb 131072                     ; BSP also loads desktop ELF through the VFS
stack_top:

section .data
align 8
gdt64:
    dq 0                                                ; zero descriptor
.code: equ $ - gdt64
    dq (1 << 43) | (1 << 44) | (1 << 47) | (1 << 53)    ; 64-bit code segment
.data: equ $ - gdt64
    dq (1 << 41) | (1 << 44) | (1 << 47)                ; 64-bit data segment
    dq 0x00AFFA000000FFFF         ; ring 3 code, selector 0x1B
    dq 0x00CFF2000000FFFF         ; ring 3 data, selector 0x23
.tss:
    times 256 dq 0, 0 ; one TSS per logical CPU
.pointer:
    dw $ - gdt64 - 1
    dq gdt64

section .text
global _start
extern kernel_main

_start:
    mov esp, stack_top
    mov edi, ebx                    ; multiboot2 info pointer in RDI (first arg for System V ABI)
    mov esi, eax                    ; multiboot2 magic in RSI (second arg for System V ABI)

    ; setting table (identity map first 1 Gb for 2 Mb)
    mov eax, pdpt_table
    or eax, 0b11                    ; Present + Writable
    mov [pml4_table], eax

    mov eax, pd_table
    or eax, 0b11
    mov [pdpt_table], eax

    xor ecx, ecx
.map_pd:
    mov eax, 0x200000               ; 2 Mb
    mul ecx
    or eax, 0b10000011              ; Present + Writable + Huge Page (2 Mb)
    mov [pd_table + ecx * 8], eax
    inc ecx
    cmp ecx, 512
    jne .map_pd

    ; loading PML4 into CR3
    mov eax, pml4_table
    mov cr3, eax

    ; enabling PAE (CR4.PAE)
    mov eax, cr4
    or eax, 1 << 5
    or eax, 1 << 9
    or eax, 1 << 10
    mov cr4, eax

    ; enabling Long Mode (EFER.LME)
    mov ecx, 0xC0000080
    rdmsr
    or eax, 1 << 8
    wrmsr

    ; enabling Paging (CR0.PG)
    mov eax, cr0
    and eax, ~(1 << 2)             ; clear CR0.EM
    or eax, 1 << 1                 ; set CR0.MP
    or eax, 1 << 31
    mov cr0, eax

    ; loading 64-bit GDT and jump into 64-bit code segment
    lgdt [gdt64.pointer]
    jmp gdt64.code:long_mode_start

bits 64
long_mode_start:
    mov ax, gdt64.data
    mov ss, ax
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax

    mov rsp, stack_top              ; guarantee an aligned 64-bit stack
    fninit
    cld
    call kernel_main

    cli
.hang:
    hlt
    jmp .hang

extern USE_XSAVE
%define SIMD_SIZE 832
%define SIMD_OFFSET 64

; Standard format, XCR0=7. Scratch registers EAX, EDX.
%macro SAVE_SIMD 1
    cmp byte [rel USE_XSAVE], 0
    je %%legacy
    ; XSAVE merges XSTATE_BV and leaves reserved header bytes untouched.
    xor eax, eax
%assign header 512
%rep 8
    mov [%1 + header], rax
%assign header header+8
%endrep
    mov eax, 7
    xor edx, edx
    xsave64 [%1]
    jmp %%done
%%legacy:
    fxsave64 [%1]
%%done:
%endmacro

%macro RESTORE_SIMD 1
    cmp byte [rel USE_XSAVE], 0
    je %%legacy
    mov eax, 7
    xor edx, edx
    xrstor64 [%1]
    jmp %%done
%%legacy:
    fxrstor64 [%1]
%%done:
%endmacro

extern keyboard_handler_inner
extern mouse_handler_inner
extern timer_handler_inner
extern schedule_handler_inner
extern xhci_irq_handler
extern tlb_handler_inner

%macro irq_stub 2
global %1
%1:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15

    ; Align the temporary call stack without losing the interrupted stack pointer.
    mov rax, rsp
    and rsp, -64
    sub rsp, SIMD_OFFSET + SIMD_SIZE
    mov [rsp], rax
    SAVE_SIMD rsp + SIMD_OFFSET
    cld
    call %2
    RESTORE_SIMD rsp + SIMD_OFFSET
    mov rsp, [rsp]

    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax

    iretq
%endmacro

; IRQ1 is the keyboard; IRQ0 is the PIT timer.
irq_stub keyboard_isr_stub, keyboard_handler_inner
irq_stub mouse_isr_stub, mouse_handler_inner
irq_stub xhci_isr_stub, xhci_irq_handler
irq_stub tlb_isr_stub, tlb_handler_inner

%macro scheduling_irq_stub 2
global %1
%1:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15

    mov rdi, rsp
    and rsp, -64
    sub rsp, SIMD_OFFSET + SIMD_SIZE
    SAVE_SIMD rsp + SIMD_OFFSET
    lea rsi, [rsp + SIMD_OFFSET]
    mov rdx, rsp
    cld
    call %2
    mov rcx, [rsp + 8]
    RESTORE_SIMD rcx
    mov rsp, [rsp]

    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    iretq
%endmacro

scheduling_irq_stub timer_isr_stub, timer_handler_inner
scheduling_irq_stub schedule_isr_stub, schedule_handler_inner

; ─── Default IRQ stub (sends EOI to PIC1 and returns) ───────────────────────
global default_irq_stub
default_irq_stub:
    push rax
    mov al, 0x20
    out 0x20, al
    pop rax
    iretq

; ─── Default ISR stub (just iretq) ──────────────────────────────────────────
global default_isr_stub
default_isr_stub:
    iretq

extern exception_handler_inner

%macro PUSH_EXCEPTION_REGISTERS 0
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
%endmacro

%macro CALL_EXCEPTION_HANDLER 0
    ; Pass an aligned stack to Rust while preserving the original exception frame.
    mov rax, rsp
    and rsp, -64
    sub rsp, SIMD_OFFSET + SIMD_SIZE
    mov [rsp], rax
    SAVE_SIMD rsp + SIMD_OFFSET
    cld
    call exception_handler_inner
    ; Only a resolved user page fault returns. Skip the CPU error word.
    RESTORE_SIMD rsp + SIMD_OFFSET
    mov rsp, [rsp]
    jmp restore_fault_frame
%endmacro

%macro isr_no_err_stub 1
global isr_stub_%1
isr_stub_%1:
    PUSH_EXCEPTION_REGISTERS
    mov rdi, %1
    xor esi, esi
    mov rdx, [rsp + 120]     ; interrupted RIP
    mov rcx, [rsp + 128]     ; interrupted CS
    mov r8, [rsp + 136]      ; interrupted RFLAGS
    CALL_EXCEPTION_HANDLER
%endmacro

%macro isr_err_stub 1
global isr_stub_%1
isr_stub_%1:
    PUSH_EXCEPTION_REGISTERS
    mov rdi, %1
    mov rsi, [rsp + 120]     ; CPU-pushed exception error code
    mov rdx, [rsp + 128]     ; interrupted RIP
    mov rcx, [rsp + 136]     ; interrupted CS
    mov r8, [rsp + 144]      ; interrupted RFLAGS
    CALL_EXCEPTION_HANDLER
%endmacro

isr_no_err_stub 0
isr_no_err_stub 1
isr_no_err_stub 2
isr_no_err_stub 3
isr_no_err_stub 4
isr_no_err_stub 5
isr_no_err_stub 6
isr_no_err_stub 7
isr_err_stub 8
isr_err_stub 10
isr_err_stub 11
isr_err_stub 12
isr_err_stub 13
isr_err_stub 14
isr_err_stub 17
isr_err_stub 21
isr_err_stub 29
isr_err_stub 30

isr_no_err_stub 9
isr_no_err_stub 15
isr_no_err_stub 16
isr_no_err_stub 18
isr_no_err_stub 19
isr_no_err_stub 20
isr_no_err_stub 22
isr_no_err_stub 23
isr_no_err_stub 24
isr_no_err_stub 25
isr_no_err_stub 26
isr_no_err_stub 27
isr_no_err_stub 28
isr_no_err_stub 31

section .rodata align=8
global exception_stub_table
exception_stub_table:
    dq isr_stub_0, isr_stub_1, isr_stub_2, isr_stub_3
    dq isr_stub_4, isr_stub_5, isr_stub_6, isr_stub_7
    dq isr_stub_8, isr_stub_9, isr_stub_10, isr_stub_11
    dq isr_stub_12, isr_stub_13, isr_stub_14, isr_stub_15
    dq isr_stub_16, isr_stub_17, isr_stub_18, isr_stub_19
    dq isr_stub_20, isr_stub_21, isr_stub_22, isr_stub_23
    dq isr_stub_24, isr_stub_25, isr_stub_26, isr_stub_27
    dq isr_stub_28, isr_stub_29, isr_stub_30, isr_stub_31

; APs receive SIPIs with vector 8 and execute this copied page at 0x8000.
section .ap_trampoline align=16
bits 16
global ap_trampoline_start
global ap_trampoline_end
global ap_trampoline_cr3
global ap_trampoline_stack
global ap_trampoline_entry
global ap_trampoline_apic_id
ap_trampoline_start:
    cli
    xor ax, ax
    mov ds, ax
    mov ss, ax
    mov sp, 0x7000
    lgdt [0x8000 + ap_gdt_descriptor - ap_trampoline_start]
    mov eax, cr0
    or eax, 1
    mov cr0, eax
    jmp dword 0x18:(0x8000 + ap_protected_mode - ap_trampoline_start)

bits 32
ap_protected_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov eax, cr4
    or eax, 1 << 5
    or eax, 1 << 9
    or eax, 1 << 10
    mov cr4, eax
    mov eax, [0x8000 + ap_trampoline_cr3 - ap_trampoline_start]
    mov cr3, eax
    mov ecx, 0xC0000080
    rdmsr
    or eax, 1 << 8
    wrmsr
    mov eax, cr0
    and eax, ~(1 << 2)
    or eax, 1 << 1
    or eax, 1 << 31
    mov cr0, eax
    jmp 0x08:(0x8000 + ap_long_mode - ap_trampoline_start)

bits 64
ap_long_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    mov ss, ax
    ; The heap-backed AP stack can already have NX set by the BSP.
    mov eax, 0x80000001
    cpuid
    bt edx, 20
    jnc .stack_ready
    mov ecx, 0xc0000080
    rdmsr
    bts eax, 11
    wrmsr
.stack_ready:
    mov rsp, [abs 0x8000 + ap_trampoline_stack - ap_trampoline_start]
    fninit
    mov edi, [abs 0x8000 + ap_trampoline_apic_id - ap_trampoline_start]
    mov rax, [abs 0x8000 + ap_trampoline_entry - ap_trampoline_start]
    call rax
.halt:
    cli
    hlt
    jmp .halt

align 8
ap_gdt:
    dq 0
    dq 0x00AF9A000000FFFF
    dq 0x00CF92000000FFFF
    dq 0x00CF9A000000FFFF
    dq 0x00CF92000000FFFF
ap_gdt_end:
ap_gdt_descriptor:
    dw ap_gdt_end - ap_gdt - 1
    dd 0x8000 + ap_gdt - ap_trampoline_start
align 8
ap_trampoline_cr3:
    dd 0
ap_trampoline_stack:
    dq 0
ap_trampoline_entry:
    dq 0
ap_trampoline_apic_id:
    dd 0
ap_trampoline_end:

bits 64
section .bss
alignb 16
user_tss: resb 256 * 128
alignb 16
user_interrupt_stack: resb 131072
user_interrupt_stack_top:
child_interrupt_stack: resb 131072
child_interrupt_stack_top:
grandchild_interrupt_stack: resb 131072
grandchild_interrupt_stack_top:
great_grandchild_interrupt_stack: resb 131072


section .rodata
align 64
initial_user_fpu:
    dw 0x037F
    times 22 db 0
    dd 0x1F80
    times SIMD_SIZE - 28 db 0

global builtin_user_start, builtin_user_end
builtin_user_start:
    lea rdi, [rel .message]
    mov esi, .message_end - .message
    xor eax, eax
    int 0x80
    cmp rax, rsi
    jne .failed
    xor edi, edi
    jmp .exit
.failed:
    mov edi, 1
.exit:
    mov eax, 1
    int 0x80
    ud2
.message: db "Hello from userspace (built-in)", 10
.message_end:
builtin_user_end:

global user_elf_start, user_elf_end
user_elf_start:
    incbin "build/hello.elf"
user_elf_end:

global std_elf_start, std_elf_end
std_elf_start:
    incbin "build/std-demo.elf"
std_elf_end:

global rootfs_start, rootfs_end
rootfs_start:
    incbin "build/rootfs.img"
rootfs_end:

section .text
global user_tss_init
user_tss_init:
    ; edi = logical CPU. The last 16 bytes of each slot are kernel-only.
    lea r10, [rel user_tss]
    mov eax, edi
    shl eax, 7
    add r10, rax
    lea rax, [rel user_interrupt_stack_top]
    test edi, edi
    jz .stack
    mov rax, rsi ; per-AP interrupt stack top
.stack:
    lea r11, [rel gdt64.tss]
    shl edi, 4
    add r11, rdi
    mov [r10 + 4], rax     ; RSP0
    mov word [r10 + 102], 104 ; I/O bitmap lies beyond the TSS limit
    mov rax, r10
    mov word [r11], 103
    mov word [r11 + 2], ax
    shr rax, 16
    mov byte [r11 + 4], al
    mov byte [r11 + 5], 0x89
    shr rax, 8
    mov byte [r11 + 7], al
    shr rax, 8
    mov dword [r11 + 8], eax
    lgdt [rel gdt64.pointer]
    lea eax, [rdi + 0x28]
    ltr ax
    ret

%macro LOCAL_TSS 0
    str r10w
    movzx r10d, r10w
    sub r10d, 0x28
    lea r11, [rel user_tss]
    lea r10, [r11 + r10 * 8]
%endmacro

%macro SAVE_USER_RETURN 0
    LOCAL_TSS
    pushfq
    cli
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    ; Keep the return context on the caller's stack. A child takes interrupts
    ; on its own stack while the parent's syscall frame is suspended.
    mov r11, rdx                 ; user CR3
    mov rax, rsp
    and rsp, -64
    sub rsp, SIMD_SIZE + 64
    mov [rsp + SIMD_SIZE + 24], rax
    SAVE_SIMD rsp
    mov rax, cr3
    mov [rsp + SIMD_SIZE], rax
    mov rax, [r10 + 112]
    mov [rsp + SIMD_SIZE + 8], rax
    mov r9, [r10 + 4]
    mov [rsp + SIMD_SIZE + 16], r9
    test rax, rax
    jz %%enter
    ; RUN permits three nested children, each with its own 128 KiB stack.
    add r9, child_interrupt_stack_top - user_interrupt_stack_top
    mov [r10 + 4], r9
%%enter:
    mov [r10 + 112], rsp
%endmacro

global user_enter
user_enter:                         ; entry, user RSP, user CR3, argc, argv
    SAVE_USER_RETURN
    RESTORE_SIMD rel initial_user_fpu
    mov cr3, r11
    push 0x23
    push rsi
    push 0x202
    push 0x1B
    push rdi
    mov rdi, rcx
    mov rsi, r8
    xor eax, eax
    xor ebx, ebx
    xor ecx, ecx
    xor edx, edx
    xor ebp, ebp
    xor r8d, r8d
    xor r9d, r9d
    xor r10d, r10d
    xor r11d, r11d
    xor r12d, r12d
    xor r13d, r13d
    xor r14d, r14d
    xor r15d, r15d
    iretq

global user_resume
user_resume:                        ; saved frame, SIMD state, user CR3
    SAVE_USER_RETURN
    RESTORE_SIMD rsi
    mov cr3, r11
    mov rsp, rdi
    jmp restore_user_frame

global user_leave
user_leave:                         ; return status to the caller of user_enter
    cli
    LOCAL_TSS
    mov rsp, [r10 + 112]
    mov rax, [rsp + SIMD_SIZE]
    mov cr3, rax
    mov rax, [rsp + SIMD_SIZE + 8]
    mov [r10 + 112], rax
    mov rax, [rsp + SIMD_SIZE + 16]
    mov [r10 + 4], rax
    RESTORE_SIMD rsp
    mov rsp, [rsp + SIMD_SIZE + 24]
    mov rax, rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    popfq
    ret

extern user_syscall
global user_syscall_stub
user_syscall_stub:
    PUSH_EXCEPTION_REGISTERS
    mov rdi, rsp
    and rsp, -64
    sub rsp, SIMD_OFFSET + SIMD_SIZE
    mov [rsp], rdi
    SAVE_SIMD rsp + SIMD_OFFSET
    lea rsi, [rsp + SIMD_OFFSET]
    cld
    call user_syscall
    RESTORE_SIMD rsp + SIMD_OFFSET
    mov rsp, [rsp]
%macro POP_USER_REGISTERS 0
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
%endmacro
restore_user_frame:
    POP_USER_REGISTERS
    iretq
restore_fault_frame:
    POP_USER_REGISTERS
    add rsp, 8
    iretq
