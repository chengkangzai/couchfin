fn main() {
    // the interface's translations (lang/<locale>/LC_MESSAGES/couchfin.po), shared with the
    // Rust strings in src/i18n.rs, so a sentence has no per-component context
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile");
    println!("cargo:rerun-if-changed=lang");
}
