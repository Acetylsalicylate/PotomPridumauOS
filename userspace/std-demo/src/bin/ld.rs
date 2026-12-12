//! Static ELF64 linker for the PotomPridumauOS x86-64 process ABI.
use std::{collections::BTreeMap, env, fs, process::ExitCode};

const BASE: usize = 1 << 39;
const PAGE: usize = 4096;
const LIMIT: usize = 28 << 20;
const HEAP: usize = 2 << 20;
type Result<T> = std::result::Result<T, String>;

fn bytes(data: &[u8], at: usize, size: usize) -> Result<&[u8]> {
    data.get(at..at.checked_add(size).ok_or("ELF offset overflow")?)
        .ok_or_else(|| "truncated ELF record".into())
}

fn num(data: &[u8], at: usize, size: usize) -> Result<usize> {
    let mut buf = [0; 8];
    buf[..size].copy_from_slice(bytes(data, at, size)?);
    Ok(u64::from_le_bytes(buf) as usize)
}

fn put(data: &mut [u8], at: usize, size: usize, value: usize) {
    data[at..at + size].copy_from_slice(&value.to_le_bytes()[..size]);
}

fn align(n: usize, a: usize) -> Result<usize> {
    let a = a.max(1);
    if !a.is_power_of_two() || a > LIMIT {
        return Err("invalid section alignment".into());
    }
    n.checked_next_multiple_of(a)
        .filter(|&v| v <= LIMIT)
        .ok_or_else(|| "image too large".into())
}

struct Section<'a> {
    kind: usize,
    flags: usize,
    data: &'a [u8],
    size: usize,
    link: usize,
    info: usize,
    alignment: usize,
    offset: Option<usize>,
}

struct Object<'a> {
    sections: Vec<Section<'a>>,
    symbols: &'a [u8],
    strings: &'a [u8],
    symtab: usize,
}

impl<'a> Object<'a> {
    fn parse(input: &'a [u8]) -> Result<Self> {
        if bytes(input, 0, 7)? != b"\x7fELF\x02\x01\x01"
            || num(input, 16, 2)? != 1
            || num(input, 18, 2)? != 62
            || num(input, 20, 4)? != 1
            || num(input, 58, 2)? != 64
        {
            return Err("expected x86-64 ELF64 relocatable object".into());
        }
        let headers = bytes(input, num(input, 40, 8)?, num(input, 60, 2)? * 64)?;
        let mut sections = Vec::new();
        sections
            .try_reserve_exact(headers.len() / 64)
            .map_err(|_| "too many sections")?;
        let mut symtab = None;
        for h in headers.chunks_exact(64) {
            let kind = num(h, 4, 4)?;
            let flags = num(h, 8, 8)?;
            let size = num(h, 32, 8)?;
            if flags & 2 != 0
                && (!matches!(kind, 1 | 7 | 8) || flags & 5 == 5 || flags & 0xc00 != 0)
            {
                return Err(
                    "unsupported allocatable section (TLS, W+X or nonstandard type)".into(),
                );
            }
            if kind == 2 && symtab.replace(sections.len()).is_some() {
                return Err("multiple symbol tables".into());
            }
            if matches!(kind, 2 | 4) && (num(h, 56, 8)? != 24 || size % 24 != 0) || kind == 9 {
                return Err("expected ELF64 symbols and RELA relocations".into());
            }
            sections.push(Section {
                kind,
                flags,
                size,
                alignment: num(h, 48, 8)?,
                link: num(h, 40, 4)?,
                info: num(h, 44, 4)?,
                data: if kind == 8 {
                    &[]
                } else {
                    bytes(input, num(h, 24, 8)?, size)?
                },
                offset: None,
            });
        }
        let symtab = symtab.ok_or("missing symbol table")?;
        let symbols = sections[symtab].data;
        let strings = sections
            .get(sections[symtab].link)
            .filter(|s| s.kind == 3)
            .ok_or("invalid symbol string table")?
            .data;
        Ok(Self {
            sections,
            symbols,
            strings,
            symtab,
        })
    }

    fn name(&self, sym: &[u8]) -> Result<&'a str> {
        let tail = self
            .strings
            .get(num(sym, 0, 4)?..)
            .ok_or("invalid symbol name")?;
        let end = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or("unterminated symbol name")?;
        std::str::from_utf8(&tail[..end]).map_err(|_| "non-UTF8 symbol".into())
    }

    fn value(&self, sym: &[u8]) -> Result<Option<usize>> {
        let value = num(sym, 8, 8)?;
        match num(sym, 6, 2)? {
            0 => Ok(None),
            0xfff1 => Ok(Some(value)),
            0xfff2 => Err("COMMON symbols require -fno-common".into()),
            index => {
                let section = self.sections.get(index).ok_or("invalid symbol section")?;
                if value > section.size {
                    return Err("symbol outside section".into());
                }
                Ok(section.offset.map(|off| BASE + off + value))
            }
        }
    }
}

fn grow(out: &mut Vec<u8>, size: usize) -> Result<()> {
    if size > LIMIT {
        return Err("image too large".into());
    }
    if size > out.len() {
        out.try_reserve_exact(size - out.len())
            .map_err(|_| "insufficient memory for output")?;
        out.resize(size, 0);
    }
    Ok(())
}

fn link(inputs: &[Vec<u8>], entry: &str) -> Result<Vec<u8>> {
    let mut objects = inputs
        .iter()
        .map(|v| Object::parse(v))
        .collect::<Result<Vec<_>>>()?;
    let mut out = vec![0; PAGE];
    let mut cursor = PAGE;
    let mut ph = 64;
    let mut got = BTreeMap::new();
    let mut globals = BTreeMap::new();
    let mut code_end = 0;
    // Virtual addresses are BASE + file offset. Keep NOBITS last in RW.
    for permissions in [5, 4, 6] {
        cursor = align(cursor, PAGE)?;
        let start = cursor;
        for nobits in [false, true] {
            for obj in &mut objects {
                for s in &mut obj.sections {
                    let flags = if s.flags & 4 != 0 {
                        5
                    } else if s.flags & 1 != 0 {
                        6
                    } else {
                        4
                    };
                    if s.flags & 2 == 0 || flags != permissions || (s.kind == 8) != nobits {
                        continue;
                    }
                    if nobits && permissions != 6 {
                        return Err("expected writable BSS".into());
                    }
                    cursor = align(cursor, s.alignment)?;
                    s.offset = Some(cursor);
                    let end = cursor
                        .checked_add(s.size)
                        .filter(|&v| v <= LIMIT)
                        .ok_or("image too large")?;
                    if !nobits && s.size != 0 {
                        grow(&mut out, end)?;
                        out[cursor..end].copy_from_slice(s.data);
                    }
                    cursor = end;
                }
            }
            if permissions == 6 && !nobits {
                // Reserve one slot per GOT reference before placing BSS.
                for (id, obj) in objects.iter().enumerate() {
                    for rel in obj.sections.iter().filter(|s| s.kind == 4) {
                        if obj
                            .sections
                            .get(rel.info)
                            .ok_or("bad relocation target")?
                            .offset
                            .is_none()
                        {
                            continue;
                        }
                        for r in rel.data.chunks_exact(24) {
                            if matches!(num(r, 8, 4)?, 9 | 41 | 42) {
                                let key = (id, num(r, 12, 4)?);
                                if let std::collections::btree_map::Entry::Vacant(slot) =
                                    got.entry(key)
                                {
                                    cursor = align(cursor, 8)?;
                                    slot.insert(cursor);
                                    cursor += 8;
                                }
                            }
                        }
                    }
                }
                grow(&mut out, cursor)?;
            }
        }
        if permissions == 5 {
            code_end = cursor;
        }
        if permissions == 6 {
            cursor = align(cursor, PAGE)?;
            globals.insert("__heap_start", (BASE + cursor, false));
            globals.insert("__heap_size", (HEAP, false));
            cursor += HEAP;
            if cursor > LIMIT {
                return Err("no room for heap".into());
            }
        }
        if cursor == start {
            continue;
        }
        put(&mut out, ph, 4, 1);
        put(&mut out, ph + 4, 4, permissions);
        let file_size = out.len().saturating_sub(start);
        for (i, v) in [
            start,
            BASE + start,
            BASE + start,
            file_size,
            cursor - start,
            PAGE,
        ]
        .into_iter()
        .enumerate()
        {
            put(&mut out, ph + 8 + i * 8, 8, v);
        }
        ph += 56;
    }
    for obj in &objects {
        for sym in obj.symbols.chunks_exact(24) {
            let binding = sym[4] >> 4;
            if binding == 0 {
                continue;
            }
            let Some(address) = obj.value(sym)? else {
                continue;
            };
            let name = obj.name(sym)?;
            let weak = binding == 2;
            if let Some(&(_, old_weak)) = globals.get(name) {
                if weak {
                    continue;
                }
                if !old_weak {
                    return Err(format!("duplicate symbol: {name}"));
                }
            }
            globals.insert(name, (address, weak));
        }
    }
    for (id, obj) in objects.iter().enumerate() {
        for rel in obj.sections.iter().filter(|s| s.kind == 4) {
            let target = obj.sections.get(rel.info).ok_or("bad relocation target")?;
            let Some(base) = target.offset else { continue };
            if rel.link != obj.symtab || target.kind == 8 {
                return Err("invalid relocation section".into());
            }
            for r in rel.data.chunks_exact(24) {
                let kind = num(r, 8, 4)?;
                if kind == 0 {
                    continue;
                }
                let index = num(r, 12, 4)?;
                let sym = bytes(obj.symbols, index * 24, 24)?;
                let name = obj.name(sym)?;
                let mut value = if sym[4] >> 4 == 0 {
                    obj.value(sym)?.ok_or("invalid local symbol")?
                } else if let Some(&(v, _)) = globals.get(name) {
                    v
                } else if sym[4] >> 4 == 2 {
                    0
                } else {
                    return Err(format!("undefined symbol: {name}"));
                };
                let offset = num(r, 0, 8)?;
                let width = if matches!(kind, 1 | 24) { 8 } else { 4 };
                bytes(target.data, offset, width)?;
                let at = base + offset;
                if matches!(kind, 9 | 41 | 42) {
                    let slot = got[&(id, index)];
                    put(&mut out, slot, 8, value);
                    value = BASE + slot;
                }
                let absolute = value as i128 + num(r, 16, 8)? as i64 as i128;
                let relative = absolute - (BASE + at) as i128;
                let overflow = || format!("relocation {kind} overflow for {name}");
                let result = match kind {
                    1 => absolute as usize,
                    24 => relative as usize,
                    2 | 4 | 9 | 41 | 42 => {
                        i32::try_from(relative).map_err(|_| overflow())? as usize
                    }
                    10 => u32::try_from(absolute).map_err(|_| overflow())? as usize,
                    11 => i32::try_from(absolute).map_err(|_| overflow())? as usize,
                    _ => return Err(format!("unsupported x86-64 relocation {kind}")),
                };
                put(&mut out, at, width, result);
            }
        }
    }
    let &(address, _) = globals
        .get(entry)
        .ok_or_else(|| format!("missing entry: {entry}"))?;
    if !(BASE + PAGE..BASE + code_end).contains(&address) {
        return Err("entry outside text".into());
    }
    out[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    for (at, size, value) in [
        (16, 2, 2),
        (18, 2, 62),
        (20, 4, 1),
        (24, 8, address),
        (32, 8, 64),
        (52, 2, 64),
        (54, 2, 56),
        (56, 2, (ph - 64) / 56),
    ] {
        put(&mut out, at, size, value);
    }
    Ok(out)
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut output = String::from("a.out");
    let mut entry = String::from("_start");
    let mut inputs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => output = args.next().ok_or("missing output path")?,
            "-e" => entry = args.next().ok_or("missing entry name")?,
            "--version" => {
                println!("PotomPridumauOS ld (ELF64 x86-64)");
                return Ok(());
            }
            _ if arg.starts_with('-') => return Err(format!("unsupported option {arg}")),
            _ => inputs.push(fs::read(&arg).map_err(|e| format!("{arg}: {e}"))?),
        }
    }
    if inputs.is_empty() {
        return Err("usage: ld [-e ENTRY] [-o OUTPUT] FILE.o ...".into());
    }
    let image = link(&inputs, &entry)?;
    fs::write(&output, image).map_err(|e| format!("{output}: {e}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ld: {e}");
            ExitCode::FAILURE
        }
    }
}
