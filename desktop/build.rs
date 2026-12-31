//! Convert the pinned generator's C byte literal into a native COFF object.
//! This is intentionally not a Win32 resource or a DLL: link.exe links the
//! data symbol and the ABI provider in an ordinary static library.
use std::{env, fs, io::{BufRead, BufReader}, path::PathBuf};
use object::{Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope};
use object::write::{Object, Symbol, SymbolSection};

fn main() {
    println!("cargo:rerun-if-env-changed=MSD_KERNEL_BUNDLE");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    assert_eq!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64"), "Windows x64 required");
    let source = env::var_os("MSD_KERNEL_BUNDLE").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../vendor/libkrunfw/kernel.c"));
    println!("cargo:rerun-if-changed={}", source.display());
    let reader = BufReader::new(fs::File::open(&source).expect(
        "Build the pinned Windows libkrunfw kernel.c first, or set MSD_KERNEL_BUNDLE"));
    let mut bytes = Vec::new();
    let (mut load, mut entry) = (None, None);
    for line in reader.lines() {
        let line = line.expect("read kernel.c");
        for (key, value) in [("*load_addr", &mut load), ("*entry_addr", &mut entry)] {
            if let Some(rhs) = line.trim().strip_prefix(key).and_then(|v|v.trim().strip_prefix('=')) {
                let number = rhs.trim().trim_end_matches(';').trim();
                *value = Some(if let Some(hex) = number.strip_prefix("0x") {
                    u64::from_str_radix(hex, 16).expect("kernel address")
                } else { number.parse::<u64>().expect("kernel address") });
            }
        }
        let mut rest = line.as_str();
        while let Some((_, escaped)) = rest.split_once("\\x") {
            let len = escaped.bytes().take(2).take_while(|b|b.is_ascii_hexdigit()).count();
            assert!(len > 0, "invalid kernel bundle byte");
            bytes.push(u8::from_str_radix(&escaped[..len], 16).unwrap());
            rest = &escaped[len..];
        }
    }
    let load = load.expect("kernel load address missing");
    let entry = entry.expect("kernel entry address missing");
    assert!(!bytes.is_empty(), "empty kernel bundle");
    let size = bytes.len();
    let mut obj = Object::new(BinaryFormat::Coff, Architecture::X86_64, Endianness::Little);
    let section = obj.add_section(Vec::new(), b".rdata".to_vec(), SectionKind::ReadOnlyData);
    obj.append_section_data(section, &bytes, 16);
    obj.add_symbol(Symbol {
        name: b"msd_kernel_data".to_vec(), value: 0, size: size as u64,
        kind: SymbolKind::Data, scope: SymbolScope::Linkage, weak: false,
        section: SymbolSection::Section(section), flags: SymbolFlags::None,
    });
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let native = out.join("msd_kernel.obj");
    fs::write(&native, obj.write().unwrap()).unwrap();
    let wrapper = out.join("msd_kernel.c");
    fs::write(&wrapper, format!(
        "#include <stdint.h>\n#include <stddef.h>\nextern const unsigned char msd_kernel_data[];\nconst void *msd_bundled_get_kernel(uint64_t *load, uint64_t *entry, size_t *size) {{ *load = {load}ULL; *entry = {entry}ULL; *size = {size}; return msd_kernel_data; }}\n"
    )).unwrap();
    cc::Build::new().file(wrapper).object(native).compile("msd_krunfw");
}
