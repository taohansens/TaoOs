const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ET_EXEC: u16 = 2;
const EM_X86_64: u16 = 0x3E;
const PT_LOAD: u32 = 1;

const USER_SPACE_MIN: u64 = 0x2400000;
const USER_SPACE_MAX: u64 = 0x4000000;

#[repr(C)]
struct Elf64Ehdr {
    e_ident: [u8; 16],
    e_type: u16,
    e_machine: u16,
    e_version: u32,
    e_entry: u64,
    e_phoff: u64,
    e_shoff: u64,
    e_flags: u32,
    e_ehsize: u16,
    e_phentsize: u16,
    e_phnum: u16,
    e_shentsize: u16,
    e_shnum: u16,
    e_shstrndx: u16,
}

#[repr(C)]
struct Elf64Phdr {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_paddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
}

pub struct LoadedElf {
    pub entry: u64,
    pub brk_start: u64,
    pub phdr_vaddr: u64,
    pub phent: u64,
    pub phnum: u64,
}

pub unsafe fn load_elf(elf_base: *const u8, elf_len: usize) -> Result<LoadedElf, &'static str> {
    if elf_len < core::mem::size_of::<Elf64Ehdr>() {
        return Err("Arquivo ELF muito pequeno");
    }

    let ehdr = &*(elf_base as *const Elf64Ehdr);

    if ehdr.e_ident[0..4] != ELF_MAGIC {
        return Err("Magic bytes invalidos (nao eh ELF)");
    }
    if ehdr.e_ident[4] != ELFCLASS64 {
        return Err("Apenas ELF 64-bits suportado");
    }
    if ehdr.e_type != ET_EXEC {
        return Err("Apenas executaveis estaticos ET_EXEC suportados");
    }
    if ehdr.e_machine != EM_X86_64 {
        return Err("Arquitetura nao eh x86_64");
    }

    let mut max_end: u64 = USER_SPACE_MIN;

    for i in 0..ehdr.e_phnum {
        let phdr_offset = ehdr.e_phoff as usize + (i as usize) * (ehdr.e_phentsize as usize);
        if phdr_offset + core::mem::size_of::<Elf64Phdr>() > elf_len {
            return Err("Program Header fora dos limites do ELF");
        }

        let phdr = &*(elf_base.add(phdr_offset) as *const Elf64Phdr);
        if phdr.p_type != PT_LOAD {
            continue;
        }

        let seg_end = phdr.p_vaddr.saturating_add(phdr.p_memsz);
        if phdr.p_vaddr < USER_SPACE_MIN || seg_end > USER_SPACE_MAX {
            return Err("Segmento PT_LOAD fora da faixa segura do User-Space");
        }
        if phdr.p_offset as usize + phdr.p_filesz as usize > elf_len {
            return Err("Dados do segmento fora do arquivo ELF");
        }

        // Copia o segmento (.text, .rodata, .data) para o endereço virtual esperado
        let dst = phdr.p_vaddr as *mut u8;
        let src = elf_base.add(phdr.p_offset as usize);
        if phdr.p_filesz > 0 {
            core::ptr::copy_nonoverlapping(src, dst, phdr.p_filesz as usize);
        }

        // Zera a região .bss (p_memsz > p_filesz)
        if phdr.p_memsz > phdr.p_filesz {
            let bss_len = (phdr.p_memsz - phdr.p_filesz) as usize;
            core::ptr::write_bytes(dst.add(phdr.p_filesz as usize), 0, bss_len);
        }

        if seg_end > max_end {
            max_end = seg_end;
        }
    }

    // Alinha o início do program break (brk) para cima em múltiplos de 4 KB
    let brk_start = (max_end + 0xFFF) & !0xFFF;

    Ok(LoadedElf {
        entry: ehdr.e_entry,
        brk_start,
        phdr_vaddr: USER_SPACE_MIN + ehdr.e_phoff,
        phent: ehdr.e_phentsize as u64,
        phnum: ehdr.e_phnum as u64,
    })
}
