use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::path::Path;

fn pack_probe_to_pydict<'py>(
    py: Python<'py>,
    probe: mtk_resource::PackProbe,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("kind", &probe.kind)?;
    dict.set_item("confidence", probe.confidence)?;
    dict.set_item("suggested_pack_type", probe.suggested_pack_type.as_deref())?;
    dict.set_item("evidence", probe.evidence)?;
    dict.set_item(
        "has_renderable_assets",
        probe.asset_summary.has_renderable_assets,
    )?;
    dict.set_item("has_block_assets", probe.asset_summary.has_block_assets)?;

    let details_json = serde_json::to_string(&probe.details)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    let json_mod = py.import("json")?;
    let details_dict = json_mod.call_method1("loads", (details_json,))?;
    dict.set_item("details", details_dict)?;

    dict.set_item("error", probe.error.as_deref())?;
    dict.set_item("entry_count", probe.entry_count)?;
    Ok(dict)
}

fn instance_to_pydict<'py>(
    py: Python<'py>,
    inst: mtk_resource::DiscoveredInstance,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("name", inst.name)?;
    dict.set_item("launcher_kind", inst.launcher_kind)?;
    dict.set_item("isolation_mode", inst.isolation_mode)?;
    dict.set_item("game_dir", inst.game_dir.to_string_lossy().into_owned())?;
    dict.set_item("minecraft_version", inst.minecraft_version)?;
    dict.set_item("loader", inst.loader)?;
    dict.set_item(
        "client_jar",
        inst.client_jar.map(|p| p.to_string_lossy().into_owned()),
    )?;
    let packs_list = pyo3::types::PyList::empty(py);
    for p in inst.resource_packs {
        let pd = PyDict::new(py);
        pd.set_item("path", p.path.to_string_lossy().into_owned())?;
        pd.set_item("name", p.name)?;
        pd.set_item("enabled", p.enabled)?;
        pd.set_item("priority", p.priority)?;
        packs_list.append(pd)?;
    }
    dict.set_item("resource_packs", packs_list)?;

    let mods_list = pyo3::types::PyList::empty(py);
    for m in inst.mods {
        let md = PyDict::new(py);
        md.set_item("path", m.path.to_string_lossy().into_owned())?;
        md.set_item("name", m.name)?;
        md.set_item("enabled", m.enabled)?;
        mods_list.append(md)?;
    }
    dict.set_item("mods", mods_list)?;

    let skipped_list = pyo3::types::PyList::empty(py);
    for m in inst.skipped_functional_mods {
        let md = PyDict::new(py);
        md.set_item("path", m.path.to_string_lossy().into_owned())?;
        md.set_item("name", m.name)?;
        md.set_item("enabled", m.enabled)?;
        skipped_list.append(md)?;
    }
    dict.set_item("skipped_functional_mods", skipped_list)?;
    dict.set_item("icon_key", inst.icon_key)?;
    dict.set_item("extra", inst.extra)?;
    dict.set_item(
        "custom_source_dir",
        inst.custom_source_dir
            .map(|p| p.to_string_lossy().into_owned()),
    )?;
    Ok(dict)
}

/// Probe a resource pack or client archive/folder and return metadata/classification dictionary.
#[pyfunction]
pub fn probe_pack<'py>(py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyDict>> {
    let p = Path::new(path);
    let probe = py.detach(|| mtk_resource::probe_pack(p));
    pack_probe_to_pydict(py, probe)
}

/// Reads only host environment root variables (`HOME`/`USERPROFILE`, `APPDATA`) and delegates
/// platform launcher layout resolution to `mtk_resource::default_launcher_search_roots`.
fn default_launcher_search_roots() -> std::collections::HashMap<String, Vec<std::path::PathBuf>> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from);
    mtk_resource::default_launcher_search_roots(home.as_deref(), appdata.as_deref())
}

/// Probe a batch of resource packs / mod JARs in parallel via Rayon.
#[pyfunction]
pub fn probe_packs_batch<'py>(
    py: Python<'py>,
    paths: Vec<String>,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let path_bufs: Vec<std::path::PathBuf> =
        paths.into_iter().map(std::path::PathBuf::from).collect();
    let probes = py.detach(|| mtk_resource::probe_packs_batch(&path_bufs));
    let list = pyo3::types::PyList::empty(py);
    for probe in probes {
        list.append(pack_probe_to_pydict(py, probe)?)?;
    }
    Ok(list)
}

/// Scans Minecraft launcher installations (Official, Prism, MultiMC, HMCL, PCL, Modrinth, CurseForge)
/// plus optional custom directories, returning normalized instance dicts.
#[pyfunction]
#[pyo3(signature = (custom_dirs=None, search_roots=None))]
pub fn scan_minecraft_instances<'py>(
    py: Python<'py>,
    custom_dirs: Option<Vec<String>>,
    search_roots: Option<std::collections::HashMap<String, Vec<String>>>,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let cdirs: Vec<std::path::PathBuf> = custom_dirs
        .unwrap_or_default()
        .into_iter()
        .map(std::path::PathBuf::from)
        .collect();
    let roots_map: std::collections::HashMap<String, Vec<std::path::PathBuf>> = match search_roots {
        Some(m) => m
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().map(std::path::PathBuf::from).collect()))
            .collect(),
        None => default_launcher_search_roots(),
    };
    let instances = py.detach(|| mtk_resource::scan_all_instances(&roots_map, &cdirs));
    let list = pyo3::types::PyList::empty(py);
    for inst in instances {
        list.append(instance_to_pydict(py, inst)?)?;
    }
    Ok(list)
}

/// Inspects a single user-supplied directory for Minecraft instances (Prism, Modrinth,
/// CurseForge, Official/HMCL/PCL, or standalone game folder).
#[pyfunction]
pub fn scan_custom_instance_dir<'py>(
    py: Python<'py>,
    path: &str,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let p = std::path::PathBuf::from(path);
    let instances = py.detach(|| mtk_resource::scan_custom_directory(&p));
    let list = pyo3::types::PyList::empty(py);
    for inst in instances {
        list.append(instance_to_pydict(py, inst)?)?;
    }
    Ok(list)
}

/// Validates whether a given path can serve as a vanilla client foundation.
#[pyfunction]
pub fn path_provides_vanilla_client(py: Python<'_>, path: &str) -> bool {
    let p = Path::new(path);
    py.detach(|| mtk_resource::path_provides_vanilla_client(p))
}
