//! GPU error formatting for expanded WGSL sources (`voidlith_sim::shader_prep`).
//!
//! `#include` expansion, line-origin tracking (`Expanded`), and file-watch state
//! (`ShaderSource`) live in `voidlith_sim::shader_prep` so `voidlith-gfx` and
//! `voidlith-cli` share one pure-CPU implementation.

#[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
pub(crate) use voidlith_sim::shader_prep::Expanded;
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) use voidlith_sim::shader_prep::ShaderSource;

/// The compiler's errors in `module`, whose text is `src`, one a line with the file and line
/// where the compiler gives them, or an empty string.
#[cfg(all(not(target_arch = "wasm32"), not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl")))))]
pub(crate) fn errors_in(hint: &str, src: &Expanded, module: &wgpu::ShaderModule) -> String {
    let name = src.name();
    let mut msg = String::new();
    let info = pollster::block_on(module.get_compilation_info());
    for m in info.messages.iter().filter(|m| m.message_type == wgpu::CompilationMessageType::Error) {
        if !msg.is_empty() {
            msg.push('\n');
        }
        let text = first_line(&m.message);
        match m.location.map(|l| (src.locate(l.line_number), l.line_position)) {
            Some((Some((file, line)), col)) => msg.push_str(&format!("{file}:{line}:{col}: {text}")),
            Some((None, _)) => msg.push_str(&format!("{name}: {text} (in the engine's prelude; {hint})")),
            None => msg.push_str(&format!("{name}: {text}")),
        }
    }
    msg
}

/// A compiler message on one line: what is wrong and the notes that explain it, without
/// wgpu's "Shader 'x' parsing error:" before it or the source excerpt.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn first_line(message: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for line in message.lines().map(str::trim) {
        let excerpt = line.contains('\u{2502}') || line.starts_with('\u{250c}');
        if line.is_empty() || excerpt || line == "Validation Error" || line == "Caused by:" || line.starts_with("In Device::") {
            continue;
        }
        let line = line.split_once(" error: ").map_or(line, |(_, rest)| rest);
        let line = line.strip_prefix("= ").unwrap_or(line);
        if !parts.contains(&line) {
            parts.push(line);
        }
    }
    parts.join(": ")
}
