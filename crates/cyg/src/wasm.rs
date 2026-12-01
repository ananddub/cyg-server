//! Post-link analysis of the single `game.wasm`: predict-purity verification and the optional
//! `[client] slice = true` tree-shake into a minimal browser module.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use walrus::ir::{self, Visitor};
use walrus::{ExportItem, FunctionId, FunctionKind, Module};

/// Exports of the prediction half (`cyg_predict_step`, `cyg_predict_step_world`, ...).
pub fn is_predict_export(name: &str) -> bool {
    name.starts_with("cyg_predict_")
}

/// Helper exports the browser needs next to `cyg_predict_*` (buffers, field table, memory).
pub fn is_predict_support(name: &str) -> bool {
    is_predict_export(name)
        || matches!(name, "memory" | "cyg_vals_buf" | "cyg_cmd_buf")
        // `cyg_fields{,_ptr,_len}`, `cyg_angles_{ptr,len}`, `cyg_world_buf`, `cyg_world_schema_{ptr,len,version}`
        || name.starts_with("cyg_fields")
        || name.starts_with("cyg_angles_")
        || name.starts_with("cyg_world_")
}

#[derive(Default)]
struct Callees {
    direct: Vec<FunctionId>,
    /// Signatures of the `call_indirect`s in the body: a `call_indirect` of type `T` can only
    /// reach a table function of exactly type `T` (any other target traps).
    indirect: Vec<walrus::TypeId>,
}

impl Visitor<'_> for Callees {
    fn visit_call(&mut self, i: &ir::Call) {
        self.direct.push(i.func);
    }
    fn visit_ref_func(&mut self, i: &ir::RefFunc) {
        self.direct.push(i.func);
    }
    fn visit_call_indirect(&mut self, i: &ir::CallIndirect) {
        self.indirect.push(i.ty);
    }
}

fn callees(m: &Module, f: FunctionId) -> Callees {
    let mut c = Callees::default();
    if let FunctionKind::Local(l) = &m.funcs.get(f).kind {
        ir::dfs_in_order(&mut c, l, l.entry_block());
    }
    c
}

fn func_label(m: &Module, f: FunctionId) -> String {
    let func = m.funcs.get(f);
    match &func.kind {
        FunctionKind::Import(i) => {
            format!("{}::{}", m.imports.get(i.import).module, m.imports.get(i.import).name)
        }
        _ => func.name.clone().unwrap_or_else(|| format!("{f:?}")),
    }
}

/// Names of host imports transitively reachable from the `cyg_predict_*` exports, with the
/// predict export each is reached from. `call_indirect` is handled conservatively: it may reach
/// every function of the same signature that appears in an element segment or is `ref.func`'d.
pub fn predict_host_imports(m: &Module) -> Vec<(String, String)> {
    let roots: Vec<(String, FunctionId)> = m
        .exports
        .iter()
        .filter(|e| is_predict_export(&e.name))
        .filter_map(|e| match e.item {
            ExportItem::Function(f) => Some((e.name.clone(), f)),
            _ => None,
        })
        .collect();
    let mut table_funcs: Vec<FunctionId> = Vec::new();
    for e in m.elements.iter() {
        match &e.items {
            walrus::ElementItems::Functions(fs) => table_funcs.extend(fs.iter().copied()),
            // const-expression items (`ref.func`) are rare in rustc output; the visitor above
            // already treats any `ref.func` in a body as reachable.
            walrus::ElementItems::Expressions(..) => {}
        }
    }
    let mut cache: HashMap<FunctionId, Callees> = HashMap::new();
    let mut found = Vec::new();
    for (root_name, root) in roots {
        let mut seen = HashSet::new();
        let mut stack = vec![root];
        while let Some(f) = stack.pop() {
            if !seen.insert(f) {
                continue;
            }
            if matches!(m.funcs.get(f).kind, FunctionKind::Import(_)) {
                found.push((root_name.clone(), func_label(m, f)));
                continue;
            }
            let c = cache.entry(f).or_insert_with(|| callees(m, f));
            stack.extend(c.direct.iter().copied());
            for ty in &c.indirect {
                stack.extend(table_funcs.iter().copied().filter(|t| m.funcs.get(*t).ty() == *ty));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Fail when any `cyg_predict_*` export can reach a host import.
pub fn verify_predict_pure(wasm: &[u8]) -> Result<()> {
    let m = Module::from_buffer(wasm).context("parsing wasm for predict verification")?;
    let bad = predict_host_imports(&m);
    if !bad.is_empty() {
        let list: Vec<String> = bad.iter().map(|(e, i)| format!("{e} -> {i}")).collect();
        bail!(
            "predict code reaches host imports (it must be pure to run in the browser): {}",
            list.join(", ")
        );
    }
    Ok(())
}

pub fn has_predict_exports(wasm: &[u8]) -> Result<bool> {
    let m = Module::from_buffer(wasm).context("parsing wasm")?;
    Ok(m.exports.iter().any(|e| is_predict_export(&e.name)))
}

/// Tree-shake everything not reachable from the predict exports (emit GCs the rest).
pub fn slice_predict(wasm: &[u8]) -> Result<Vec<u8>> {
    let mut m = Module::from_buffer(wasm).context("parsing wasm for slicing")?;
    if !m.exports.iter().any(|e| is_predict_export(&e.name)) {
        bail!("no cyg_predict_* exports to slice from");
    }
    let drop: Vec<_> =
        m.exports.iter().filter(|e| !is_predict_support(&e.name)).map(|e| e.id()).collect();
    for id in drop {
        m.exports.delete(id);
    }
    // the start function would pull host code back in
    m.start = None;
    walrus::passes::gc::run(&mut m);
    let out = m.emit_wasm();
    verify_predict_pure(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn support_exports_cover_the_typed_predict_abi() {
        for n in ["cyg_fields", "cyg_fields_ptr", "cyg_fields_len", "cyg_angles_ptr", "cyg_angles_len", "cyg_world_buf", "cyg_world_schema_ptr", "cyg_world_schema_len", "cyg_world_schema_version", "cyg_vals_buf", "cyg_cmd_buf", "memory"] {
            assert!(super::is_predict_support(n), "{n}");
        }
        assert!(!super::is_predict_support("cyg_room_tick"));
    }

    use super::*;

    /// Hand-built module: an `env::host` import, a pure fn, and a fn calling the host via `room`.
    fn wasm(kind: &str) -> Vec<u8> {
        use walrus::FunctionBuilder;
        let mut m = Module::default();
        let ty = m.types.add(&[], &[]);
        let (host, _) = m.add_import_func("env", "host", ty);
        let mut pure = FunctionBuilder::new(&mut m.types, &[], &[]);
        pure.func_body().i32_const(0).drop();
        let pure = pure.finish(vec![], &mut m.funcs);
        let mut room = FunctionBuilder::new(&mut m.types, &[], &[]);
        room.func_body().call(host);
        let room = room.finish(vec![], &mut m.funcs);
        let mut via = FunctionBuilder::new(&mut m.types, &[], &[]);
        via.func_body().call(room);
        let via = via.finish(vec![], &mut m.funcs);
        m.exports.add("cyg_room_tick", room);
        match kind {
            "clean" => m.exports.add("cyg_predict_step", pure),
            "dirty" => m.exports.add("cyg_predict_step", via),
            _ => panic!(),
        };
        m.emit_wasm()
    }

    #[test]
    fn clean_predict_passes() {
        assert!(verify_predict_pure(&wasm("clean")).is_ok());
    }

    #[test]
    fn transitive_host_call_is_rejected_and_named() {
        let err = verify_predict_pure(&wasm("dirty")).unwrap_err().to_string();
        assert!(err.contains("cyg_predict_step") && err.contains("env::host"), "{err}");
    }

    #[test]
    fn slice_drops_room_code_and_imports() {
        let full = wasm("clean");
        let sliced = slice_predict(&full).unwrap();
        let m = Module::from_buffer(&sliced).unwrap();
        assert!(m.exports.iter().all(|e| is_predict_support(&e.name)));
        assert_eq!(m.imports.iter().count(), 0, "host import shaken out");
        assert!(sliced.len() < full.len());
    }

    #[test]
    fn slice_of_dirty_predict_fails_and_missing_exports_error() {
        assert!(slice_predict(&wasm("dirty")).is_err());
        let mut m = Module::default();
        assert!(slice_predict(&m.emit_wasm()).is_err());
        assert!(!has_predict_exports(&Module::default().emit_wasm()).unwrap());
        assert!(has_predict_exports(&wasm("clean")).unwrap());
    }
}
