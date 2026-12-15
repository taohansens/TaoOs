use kvm_bindings::kvm_segment;
use kvm_ioctls::VcpuFd;

pub unsafe fn setup_long_mode(vcpu: &VcpuFd, mem_ptr: *mut u8) {
    // 1. Configurar Page Tables (Ponto chave para Modo 64-bits)
    // Identity Mapping de 64MB usando 32 Huge Pages de 2MB cada.
    // O endereço virtual 0x0..0x4000000 mapeia 1:1 para o físico 0x0..0x4000000.

    let pml4 = mem_ptr.add(0x1000) as *mut u64;
    let pdpt = mem_ptr.add(0x2000) as *mut u64;
    let pd   = mem_ptr.add(0x3000) as *mut u64;

    // Flags: 0x7 (Present | Read/Write | User)
    // 0x80 (Huge Page 2MB - Bit 7) -> 0x87
    // O bit User (0x04) permite que código em Ring 3 acesse a memória mapeada
    *pml4 = 0x2007; // PML4[0] aponta para o PDPT
    *pdpt = 0x3007; // PDPT[0] aponta para o PD

    for i in 0..32 {
        let phys_addr = (i as u64) * 0x200000;
        *pd.add(i) = phys_addr | 0x87;
    }

    // Mapear região MMIO (0xD000_0000 .. 0xD020_0000) para VirtIO-MMIO
    // 0xD000_0000 está em PDPT[3] (3 GB) e PD[128] (256 MB dentro do 4º GB)
    let pd_mmio = mem_ptr.add(0x5000) as *mut u64;
    *pdpt.add(3) = 0x5003; // PDPT[3] aponta para PD_MMIO
    *pd_mmio.add(128) = 0xD000_0000 | 0x9B; // Present | RW | PWT | PCD | HugePage (uncacheable MMIO)

    // 2. Configurar a GDT (Global Descriptor Table)
    let gdt = mem_ptr.add(0x4000) as *mut u64;
    *gdt.offset(0) = 0; // Null descriptor
    *gdt.offset(1) = 0x00209A0000000000; // Code Segment: L=1 (64-bit), Present, Exec/Read
    *gdt.offset(2) = 0x0000920000000000; // Data Segment: Present, Read/Write

    // 3. Modificar os Special Registers (CRs, EFER e Segmentos)
    let mut sregs = vcpu.get_sregs().expect("Falha ao ler sregs");

    sregs.cr3 = 0x1000;     // Endereço base da Tabela PML4
    sregs.cr4 = 0x620;      // PAE (0x20) | OSFXSR (0x200) | OSXMMEXCPT (0x400) -> Habilita SSE/XMM
    sregs.efer = 0x500;     // Ativar LME (Long Mode Enable) e LMA (Long Mode Active)
    sregs.cr0 = 0x80000033; // PG | NE | ET | MP | PE (FPU/SSE habilitados)

    // Configurar Segmentos baseados na GDT que criamos
    let mut seg = kvm_segment {
        base: 0, limit: 0xFFFFFFFF, selector: 1 << 3,
        type_: 11, present: 1, dpl: 0, db: 0, s: 1, l: 1, g: 1,
        avl: 0, unusable: 0, padding: 0,
    };
    
    // CS (Code Segment) aponta para índice 1 da GDT
    sregs.cs = seg;

    // Data Segments apontam para índice 2
    seg.type_ = 3;
    seg.selector = 2 << 3;
    seg.l = 0;
    seg.db = 1;
    sregs.ds = seg; sregs.es = seg; sregs.fs = seg; sregs.gs = seg; sregs.ss = seg;

    // Registrar a GDT no processador
    sregs.gdt.base = 0x4000;
    sregs.gdt.limit = 23; // Tamanho em bytes (-1) dos 3 descritores de 8 bytes

    vcpu.set_sregs(&sregs).expect("Falha ao injetar SREGS de 64-bits");
}
