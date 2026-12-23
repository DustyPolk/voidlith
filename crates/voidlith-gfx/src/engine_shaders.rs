//! The engine's own shaders (SPEC.md section 10.4): their text, and the one way every
//! pipeline of the engine is compiled from it, so the pipelines can be made again when a file
//! of the `shaders/` folder is saved.
//!
//! The text of each file is compiled into the engine. A renderer made from a checkout of the
//! engine also knows the checkout's `shaders/` folder; with hot reload on, a file saved there
//! is read, and every pipeline the engine owns is built again from the new text. A shipped
//! game, whose engine was built where that folder no longer is, has no folder and uses the
//! text compiled in.

use super::gpu::Gpu;
#[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
use super::shader_source::Expanded;
#[cfg(feature = "gfx-hot-reload")]
use voidlith_sim::stamp::{Stamp, stamp};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Build-time precompiled Vulkan SPIR-V blobs for every enabled engine shader module.
///
#[cfg(feature = "gfx-precompiled-spirv")]
pub(crate) mod spirv {
    include!(concat!(env!("OUT_DIR"), "/spirv_shaders.rs"));
}

/// The engine's shader modules and files, declared once in `shader_modules.rs` and read by
/// `build.rs` as well.
#[allow(dead_code)]
pub(crate) mod modules {
    include!("../shader_modules.rs");
}

/// Every enabled file of the `shaders/` folder, by name, with its text as the engine was built,
/// sorted by name. `build.rs` writes it from `shader_modules.rs`: files of modules whose
/// optional feature is off are left out, so their WGSL is not in `.rodata`.
/// Omitted completely in pure precompiled SPIR-V builds (`gfx-precompiled-spirv`
/// without `wgpu-wgsl`).
#[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
pub(crate) const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/engine_shader_files.rs"));

/// The stand-in text for `name` when it is a stubbed file whose feature is off, which is
/// exactly when it is missing from `FILES` (`shader_modules.rs`, `SHADER_STUBS`).
#[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
fn stub(name: &str) -> Option<&'static str> {
    modules::SHADER_STUBS.iter().find(|s| s.file == name).map(|s| s.text)
}

/// The engine's shader text a renderer builds from, and the folder it is read from again.
#[cfg(feature = "gfx-hot-reload")]
#[derive(Clone)]
pub(crate) struct EngineShaders {
    /// The folder the files are read from when saved, if there is one, and the path of each
    /// file of `FILES` in it, so that looking allocates nothing.
    dir: Option<PathBuf>,
    paths: Vec<PathBuf>,
    /// The text of each file of `FILES`, as compiled in until a save is read.
    text: Vec<Cow<'static, str>>,
    /// Each file's modification stamp when last looked at; `None` until the first look at a
    /// folder, which reads every file.
    stamps: Option<Vec<Stamp>>,
    /// Tracks which entries of `FILES` were replaced from disk via `with(...)`, so mixed
    /// `gfx-precompiled-spirv` + `gfx-hot-reload` builds use SPIR-V for unmodified shaders
    /// and WGSL for hot-reloaded ones.
    #[cfg(feature = "gfx-precompiled-spirv")]
    overridden: Vec<bool>,
}

#[cfg(feature = "gfx-hot-reload")]
impl EngineShaders {
    /// The text compiled in, watching the checkout's `shaders/` folder if it exists. The
    /// browser build has no files and watches nothing.
    pub fn new() -> EngineShaders {
        let mut s = EngineShaders {
            dir: None,
            paths: Vec::new(),
            text: FILES.iter().map(|f| Cow::Borrowed(f.1)).collect(),
            stamps: None,
            #[cfg(feature = "gfx-precompiled-spirv")]
            overridden: vec![false; FILES.len()],
        };
        let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shaders");
        if !cfg!(target_arch = "wasm32") && checkout.is_dir() {
            s.set_dir(Some(checkout));
            // The files hold the text compiled in, so only a later save is news.
            s.stamps = Some(s.paths.iter().map(|p| stamp(p)).collect());
        }
        s
    }

    /// Reads the files from `dir` from now on, or from no folder. The next `look` reads every
    /// file there and reports those whose text differs from what the renderer has.
    pub fn set_dir(&mut self, dir: Option<PathBuf>) {
        self.paths = dir.iter().flat_map(|d| FILES.iter().map(|f| d.join(f.0))).collect();
        self.dir = dir;
        self.stamps = None;
    }

    pub fn dir(&self) -> Option<&std::path::Path> {
        self.dir.as_deref()
    }

    /// Reads each file saved since the last look, and returns the new text of those whose
    /// text differs from this one's, by name. The text here stays as it was: `with` makes the
    /// text a building is tried with. A file is reported once a save, and one that cannot be
    /// read, such as one deleted, is not reported. Costs a modification time a file while
    /// nothing was saved.
    pub fn look(&mut self) -> Vec<(&'static str, String)> {
        let mut changed = Vec::new();
        let first = self.stamps.is_none();
        let stamps = self.stamps.get_or_insert_with(|| vec![None; FILES.len()]);
        for (i, path) in self.paths.iter().enumerate() {
            let now = stamp(path);
            if !first && stamps[i] == now {
                continue;
            }
            stamps[i] = now;
            if let Ok(text) = std::fs::read_to_string(path)
                && text != self.text[i]
            {
                changed.push((FILES[i].0, text));
            }
        }
        changed
    }

    /// This text with the `changes` that `look` found in place.
    pub fn with(&self, changes: Vec<(&'static str, String)>) -> EngineShaders {
        let mut next = self.clone();
        for (name, text) in changes {
            let i = FILES.iter().position(|f| f.0 == name).expect("a file look found");
            next.text[i] = Cow::Owned(text);
            #[cfg(feature = "gfx-precompiled-spirv")]
            {
                next.overridden[i] = true;
            }
        }
        next
    }

    #[cfg(feature = "gfx-precompiled-spirv")]
    pub fn is_overridden(&self, files: &[&str]) -> bool {
        std::iter::once("common.wgsl")
            .chain(files.iter().copied())
            .any(|name| FILES.iter().position(|f| f.0 == name).is_some_and(|i| self.overridden[i]))
    }

    /// The text of the engine's file `name`, such as `"quantize.wgsl"`.
    pub fn get(&self, name: &str) -> &str {
        match FILES.iter().position(|f| f.0 == name) {
            Some(i) => &self.text[i],
            None => stub(name).unwrap_or_else(|| panic!("no engine shader named {name}")),
        }
    }

    /// How messages name the file `name`: its path in the folder, or under `shaders/`.
    pub fn path(&self, name: &str) -> String {
        match &self.dir {
            Some(d) => d.join(name).display().to_string(),
            None => format!("shaders/{name}"),
        }
    }
}

/// Zero-sized shader source handle when `gfx-hot-reload` is disabled: reads compiled-in
/// shader slices directly with zero allocations and zero filesystem watches.
#[cfg(not(feature = "gfx-hot-reload"))]
#[derive(Copy, Clone, Default)]
pub(crate) struct EngineShaders;

#[cfg(not(feature = "gfx-hot-reload"))]
const _: () = assert!(std::mem::size_of::<EngineShaders>() == 0);

#[cfg(not(feature = "gfx-hot-reload"))]
impl EngineShaders {
    pub fn new() -> EngineShaders {
        EngineShaders
    }

    pub fn set_dir(&mut self, _dir: Option<PathBuf>) {}

    pub fn dir(&self) -> Option<&std::path::Path> {
        None
    }

    #[cfg(all(feature = "gfx-precompiled-spirv", feature = "wgpu-wgsl"))]
    pub fn is_overridden(&self, _files: &[&str]) -> bool {
        false
    }

    #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
    pub fn get(&self, name: &str) -> &'static str {
        match FILES.iter().find(|f| f.0 == name) {
            Some(f) => f.1,
            None => stub(name).unwrap_or_else(|| panic!("no engine shader named {name}")),
        }
    }

    #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
    pub fn path(&self, name: &str) -> String {
        format!("shaders/{name}")
    }
}

/// One building of engine pipelines. Every shader module is made through it, so that when
/// the building ends a mistake in any of them is found, with its file and line. What was
/// made meanwhile is handed out only if it ends well (`attempt`).
pub(crate) struct Build<'a> {
    pub gpu: &'a Gpu,
    #[allow(dead_code)]
    pub shaders: &'a EngineShaders,
    #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
    modules: Mutex<Vec<(wgpu::ShaderModule, Expanded)>>,
    /// An error a worker thread's jobs raised. wgpu keeps error scopes by thread, so each
    /// worker has a scope of its own and leaves its verdict here.
    #[cfg(not(target_arch = "wasm32"))]
    caught: Mutex<Option<wgpu::Error>>,
}

impl<'a> Build<'a> {
    /// Makes something of the engine's shaders with `make`: `Ok` with it if every module
    /// compiled and every pipeline was made, or the compiler's errors, each with its file
    /// and line. Waits for the graphics card's verdict; asks for the compiler's messages
    /// only when there is an error. The browser build cannot wait, so there wgpu reports a
    /// broken shader itself.
    pub fn attempt<T>(gpu: &'a Gpu, shaders: &'a EngineShaders, make: impl FnOnce(&Build) -> T) -> Result<T, String> {
        let b = Build {
            gpu,
            shaders,
            #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
            modules: Mutex::default(),
            #[cfg(not(target_arch = "wasm32"))]
            caught: Mutex::default(),
        };
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let made = make(&b);
        #[cfg(target_arch = "wasm32")]
        {
            drop(scope.pop());
            Ok(made)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let here = pollster::block_on(scope.pop());
            let Some(error) = here.or(b.caught.into_inner().unwrap()) else { return Ok(made) };
            let mut msg = String::new();
            #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
            {
                // By name, so the message does not depend on which thread finished first.
                let mut modules = b.modules.into_inner().unwrap();
                modules.sort_by(|a, b| a.1.name().cmp(b.1.name()));
                for (module, src) in &modules {
                    let errors = super::shader_source::errors_in("", src, module);
                    if !errors.is_empty() {
                        if !msg.is_empty() {
                            msg.push('\n');
                        }
                        msg.push_str(&errors);
                    }
                }
            }
            if msg.is_empty() {
                msg = super::shader_source::first_line(&error.to_string());
            }
            Err(msg)
        }
    }

    /// Runs every job of `jobs`, in no order, and returns when all are done. They are shared
    /// out over the machine's threads, this one among them, and at most eight, past which a
    /// building got no faster (SPEC 19.5); a browser has only this one.
    pub fn run(&self, jobs: Jobs) {
        #[cfg(target_arch = "wasm32")]
        jobs.queue.into_iter().for_each(|job| job());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(jobs.queue.len());
            let queue = Mutex::new(jobs.queue.into_iter());
            let work = || {
                loop {
                    let job = queue.lock().unwrap().next();
                    let Some(job) = job else { break };
                    job();
                }
            };
            std::thread::scope(|s| {
                for _ in 1..threads {
                    s.spawn(|| {
                        let scope = self.gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
                        work();
                        if let Some(e) = pollster::block_on(scope.pop()) {
                            self.caught.lock().unwrap().get_or_insert(e);
                        }
                    });
                }
                work();
            });
        }
    }

    /// A module of `common.wgsl` followed by the engine's `files`, in order.
    pub fn module(&self, label: &str, files: &[&str]) -> wgpu::ShaderModule {
        self.module_after(label, None, files)
    }

    #[cfg(feature = "gfx-precompiled-spirv")]
    fn spirv_module(&self, label: &str, files: &[&str]) -> wgpu::ShaderModule {
        let (words, entry_points) = spirv::lookup(files)
            .unwrap_or_else(|| panic!("no precompiled SPIR-V shader for {label} ({files:?})"));
        // SAFETY: `words` is a 4-byte-aligned SPIR-V binary validated and emitted at build
        // time by `naga` from the engine's own WGSL source; Vulkan `PASSTHROUGH_SHADERS`
        // was verified and negotiated on this device in `Gpu::from_adapter_async`.
        unsafe {
            self.gpu.device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(label),
                entry_points: Cow::Borrowed(entry_points),
                spirv: Some(Cow::Borrowed(words)),
                ..Default::default()
            })
        }
    }

    /// The same, with a text of the engine's own code, `(name, text)`, after `common.wgsl`.
    pub fn module_after(&self, label: &str, generated: Option<(&str, &str)>, files: &[&str]) -> wgpu::ShaderModule {
        #[cfg(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl")))]
        {
            let _ = generated;
            self.spirv_module(label, files)
        }
        #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
        {
            #[cfg(feature = "gfx-precompiled-spirv")]
            if self.gpu.passthrough_shaders && !self.shaders.is_overridden(files) {
                return self.spirv_module(label, files);
            }
            let paths: Vec<String> = std::iter::once("common.wgsl").chain(files.iter().copied()).map(|f| self.shaders.path(f)).collect();
            let mut parts: Vec<(&str, &str)> = vec![(&paths[0], self.shaders.get("common.wgsl"))];
            parts.extend(generated);
            parts.extend(files.iter().zip(&paths[1..]).map(|(f, p)| (p.as_str(), self.shaders.get(f))));
            let src = Expanded::joined(label, &parts);
            let module = self.gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(&src.text)) });
            self.modules.lock().unwrap().push((module.clone(), src));
            module
        }
    }

    /// A pipeline that runs the fragment entry `entry` of `module` over the whole target.
    pub fn fullscreen(&self, label: &str, module: &wgpu::ShaderModule, entry: &str, layouts: &[&wgpu::BindGroupLayout], targets: &[Option<wgpu::ColorTargetState>]) -> wgpu::RenderPipeline {
        let layouts: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(|l| Some(*l)).collect();
        let layout = self.gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &layouts, immediate_size: 0 });
        self.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module, entry_point: Some("fullscreen_vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module, entry_point: Some(entry), compilation_options: Default::default(), targets }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// `fullscreen` over a module of the one file `file`.
    pub fn fullscreen_file(&self, label: &str, file: &str, entry: &str, layouts: &[&wgpu::BindGroupLayout], targets: &[Option<wgpu::ColorTargetState>]) -> wgpu::RenderPipeline {
        let module = self.module(label, &[file]);
        self.fullscreen(label, &module, entry, layouts, targets)
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Job<'j> = Box<dyn FnOnce() + Send + 'j>;
#[cfg(target_arch = "wasm32")]
type Job<'j> = Box<dyn FnOnce() + 'j>;

/// Pieces of one building that do not wait on each other, such as translating a module or
/// compiling a pipeline, which are what a building's time goes to. `Build::run` runs them.
#[derive(Default)]
pub(crate) struct Jobs<'j> {
    queue: Vec<Job<'j>>,
}

/// What a job made, there once its `Jobs` ran.
pub(crate) struct Slot<T>(Arc<Mutex<Option<T>>>);

impl<T> Slot<T> {
    pub fn take(self) -> T {
        self.0.lock().unwrap().take().expect("a slot is taken after its jobs ran")
    }
}

impl<'j> Jobs<'j> {
    pub fn add<T: wgpu::WasmNotSend + 'j>(&mut self, job: impl FnOnce() -> T + wgpu::WasmNotSend + 'j) -> Slot<T> {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        self.queue.push(Box::new(move || *out.lock().unwrap() = Some(job())));
        Slot(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        feature = "debug-overlay",
        feature = "gfx-gi",
        feature = "gfx-fluid",
        feature = "gfx-water",
        feature = "gfx-fog",
        feature = "gfx-volumetrics",
        feature = "gfx-trails",
        feature = "gfx-feedback",
        feature = "gfx-world-mirrors",
        feature = "gfx-inspect",
        feature = "gfx-palette-regions",
        not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))),
    ))]
    #[test]
    fn every_file_of_the_folder_is_known() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shaders");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".wgsl")).collect();
        on_disk.sort();
        let known: Vec<&str> = FILES.iter().map(|f| f.0).collect();
        assert_eq!(on_disk, known, "FILES lists the shaders/ folder, in order");
    }

    #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
    #[test]
    fn files_match_enabled_gfx_features() {
        let has = |name: &str| FILES.iter().any(|f| f.0 == name);
        assert_eq!(has("debug.wgsl"), cfg!(feature = "debug-overlay"));
        assert_eq!(has("feedback.wgsl"), cfg!(feature = "gfx-feedback"));
        assert_eq!(has("film.wgsl"), cfg!(feature = "gfx-foresight"));
        assert_eq!(has("fluid.wgsl"), cfg!(feature = "gfx-fluid"));
        assert_eq!(has("fluid_draw.wgsl"), cfg!(feature = "gfx-fluid"));
        assert_eq!(has("fog.wgsl"), cfg!(feature = "gfx-fog"));
        assert_eq!(has("gi_cascade.wgsl"), cfg!(feature = "gfx-gi"));
        assert_eq!(has("gi_gather.wgsl"), cfg!(feature = "gfx-gi"));
        assert_eq!(has("gi_scene.wgsl"), cfg!(feature = "gfx-gi"));
        assert_eq!(has("inspect.wgsl"), cfg!(feature = "gfx-inspect"));
        assert_eq!(has("palette_mask.wgsl"), cfg!(feature = "gfx-palette-regions"));
        assert_eq!(has("palette_regions.wgsl"), cfg!(feature = "gfx-palette-regions"));
        assert_eq!(has("solids.wgsl"), cfg!(feature = "gfx-world-mirrors"));
        assert_eq!(has("terrain.wgsl"), cfg!(feature = "gfx-world-mirrors"));
        assert_eq!(has("tilemap.wgsl"), cfg!(feature = "gfx-world-mirrors"));
        assert_eq!(has("trails.wgsl"), cfg!(feature = "gfx-trails"));
        assert_eq!(has("volumetrics.wgsl"), cfg!(feature = "gfx-volumetrics"));
        assert_eq!(has("water.wgsl"), cfg!(feature = "gfx-water"));

        let s = EngineShaders::new();
        let pr = s.get("palette_regions.wgsl");
        assert!(pr.contains("resolve_palette_region"));
        assert_eq!(pr.contains("PaletteRegionsU"), cfg!(feature = "gfx-palette-regions"));
    }

    /// Whether this crate's feature `feature`, as `shader_modules.rs` names it, is on.
    #[allow(dead_code)]
    fn feature_on(feature: &str) -> bool {
        match feature {
            "gfx-gi" => cfg!(feature = "gfx-gi"),
            "gfx-fluid" => cfg!(feature = "gfx-fluid"),
            "gfx-water" => cfg!(feature = "gfx-water"),
            "gfx-fog" => cfg!(feature = "gfx-fog"),
            "gfx-volumetrics" => cfg!(feature = "gfx-volumetrics"),
            "gfx-trails" => cfg!(feature = "gfx-trails"),
            "gfx-feedback" => cfg!(feature = "gfx-feedback"),
            "gfx-world-mirrors" => cfg!(feature = "gfx-world-mirrors"),
            "gfx-inspect" => cfg!(feature = "gfx-inspect"),
            "gfx-palette-regions" => cfg!(feature = "gfx-palette-regions"),
            "gfx-foresight" => cfg!(feature = "gfx-foresight"),
            "debug-overlay" => cfg!(feature = "debug-overlay"),
            other => panic!("shader_modules.rs names the feature {other}; add it here"),
        }
    }

    #[test]
    fn shader_modules_name_only_files_and_features_that_exist() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut on_disk: Vec<String> = std::fs::read_dir(root.join("../../shaders")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".wgsl")).collect();
        on_disk.sort();
        let mut named: Vec<&str> = std::iter::once(modules::COMMON_SHADER)
            .chain(modules::SHADER_MODULES.iter().flat_map(|m| m.files.iter().copied()))
            .chain(modules::SHADER_STUBS.iter().map(|s| s.file))
            .collect();
        named.sort();
        named.dedup();
        assert_eq!(on_disk, named, "shader_modules.rs names every file of the shaders/ folder, and no other");

        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let features = manifest.split("[features]").nth(1).expect("a [features] table").split("\n[").next().unwrap();
        let declared = |f: &str| features.lines().any(|l| l.trim_start().starts_with(&format!("{f} =")));
        let mut ids = Vec::new();
        for m in modules::SHADER_MODULES {
            assert!(!ids.contains(&m.id), "module id {} is declared twice", m.id);
            ids.push(m.id);
            if let Some(f) = m.feature {
                assert!(declared(f), "module {} names the feature {f}, which Cargo.toml does not declare", m.id);
                feature_on(f);
            }
        }
        for s in modules::SHADER_STUBS {
            assert!(declared(s.feature), "the stub for {} names the feature {}, which Cargo.toml does not declare", s.file, s.feature);
            assert!(modules::SHADER_MODULES.iter().any(|m| m.feature.is_none() && m.files.contains(&s.file)), "{} needs a stub only if an always-built module uses it", s.file);
        }
    }

    #[cfg(feature = "gfx-precompiled-spirv")]
    #[test]
    fn precompiled_spirv_blobs_are_aligned_valid_and_match_enabled_features() {
        const SPIRV_MAGIC: u32 = 0x0723_0203;
        let mut expected = 0;
        for m in modules::SHADER_MODULES {
            let enabled = m.feature.is_none_or(feature_on);
            let found = spirv::lookup(m.files);
            assert_eq!(found.is_some(), enabled, "SPIR-V presence for module {} ({:?})", m.id, m.files);
            if let Some((words, eps)) = found {
                assert!(words.len() >= 5, "SPIR-V too short for {}", m.id);
                assert_eq!(words[0], SPIRV_MAGIC, "bad SPIR-V magic for {}", m.id);
                assert_eq!((words.as_ptr() as usize) % 4, 0, "unaligned SPIR-V for {}", m.id);
                assert!(!eps.is_empty(), "expected non-empty entry points for {}", m.id);
                expected += 1;
            }
        }
        assert_eq!(spirv::MODULE_COUNT, expected);
    }

    #[cfg(feature = "gfx-hot-reload")]
    #[test]
    fn a_look_reports_only_files_whose_text_changed() {
        let dir = std::env::temp_dir().join(format!("voidlith-engine-shaders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for &(name, text) in FILES {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let mut s = EngineShaders::new();
        s.set_dir(Some(dir.clone()));
        assert!(s.look().is_empty(), "a copy of the same text changes nothing");
        let light_text = FILES.iter().find(|f| f.0 == "light.wgsl").expect("light.wgsl in FILES").1;
        std::fs::write(dir.join("light.wgsl"), format!("{light_text}\n// saved\n")).unwrap();
        let changes = s.look();
        assert_eq!(changes.iter().map(|c| c.0).collect::<Vec<_>>(), vec!["light.wgsl"]);
        assert_eq!(s.get("light.wgsl"), light_text, "looking changes no text");
        let next = s.with(changes);
        assert!(next.get("light.wgsl").ends_with("// saved\n"));
        assert!(s.look().is_empty() && next.clone().look().is_empty(), "seen once");
        std::fs::remove_file(dir.join("bloom.wgsl")).unwrap();
        assert!(s.look().is_empty(), "a deleted file keeps its text");
        assert_eq!(s.get("bloom.wgsl"), FILES[0].1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "gfx-hot-reload")]
    #[test]
    fn a_mistake_on_a_worker_thread_fails_the_attempt() {
        if std::thread::available_parallelism().map_or(1, |n| n.get()) < 2 {
            return;
        }
        let gpu = Gpu::headless().unwrap();
        let shaders = EngineShaders::new().with(vec![("bloom.wgsl", "fn broken( {".to_string())]);
        let here = std::thread::current().id();
        // Two jobs that wait for each other are on two threads; the one off this thread
        // compiles the broken file.
        let met = std::sync::Barrier::new(2);
        let attempt = Build::attempt(&gpu, &shaders, |b| {
            let mut jobs = Jobs::default();
            for _ in 0..2 {
                jobs.add(|| {
                    met.wait();
                    if std::thread::current().id() != here {
                        b.module("bloom", &["bloom.wgsl"]);
                    }
                });
            }
            b.run(jobs);
        });
        let e = attempt.expect_err("a worker's mistake is the attempt's");
        assert!(e.contains("bloom.wgsl:1:"), "names the file and line: {e}");
    }
}
