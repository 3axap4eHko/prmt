use crate::error::Result;
use crate::executor::render_parsed_template;
use crate::module_trait::ModuleContext;
use crate::parser::{Token, parse};
use crate::registry::ModuleRegistry;

/// A parsed template intended for a single render.
pub struct Template<'a> {
    tokens: Vec<Token<'a>>,
    template_len: usize,
}

impl<'a> Template<'a> {
    /// Parse a template string.
    #[inline]
    pub fn new(template: &'a str) -> Self {
        Self {
            tokens: parse(template),
            template_len: template.len(),
        }
    }

    /// Render the template with the given registry and context, respecting `NO_COLOR`.
    pub fn render(&self, registry: &ModuleRegistry, context: &ModuleContext) -> Result<String> {
        render_parsed_template(&self.tokens, registry, context, false, self.template_len)
    }

    /// Get an iterator over the tokens in this template
    pub fn tokens(&self) -> impl Iterator<Item = &Token<'a>> {
        self.tokens.iter()
    }

    /// Get the number of tokens in this template
    pub fn token_count(&self) -> usize {
        self.tokens.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::detect_from;
    use crate::error::PromptError;
    use crate::module_trait::Module;
    use crate::modules::node::NodeModule;
    use crate::modules::path::PathModule;
    use crate::modules::rust::RustModule;
    use crate::style::Shell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingModule {
        calls: Arc<AtomicUsize>,
    }

    impl Module for CountingModule {
        fn render(&self, _format: &str, _context: &ModuleContext) -> Result<Option<String>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some("value".to_string()))
        }
    }

    #[test]
    fn renderers_keep_indicators_only_for_active_modules() {
        let mut registry = ModuleRegistry::new();
        registry.register("rust", Arc::new(RustModule));
        registry.register("node", Arc::new(NodeModule));
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("Cargo.toml"), "").unwrap();
        let inactive = ModuleContext {
            no_version: true,
            ..ModuleContext::default()
        };
        let active = ModuleContext {
            detection: detect_from(&["Cargo.toml"].into(), project.path()),
            ..inactive.clone()
        };

        for source in ["{rust:::[rust:]}", "{rust:::[rust:]}{node:::[node:]}"] {
            let template = Template::new(source);
            for (context, expected) in [(&inactive, ""), (&active, "[rust]")] {
                assert_eq!(template.render(&registry, context).unwrap(), expected);
                assert_eq!(
                    crate::render_template(source, &registry, context, false).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn renderers_agree_on_shell_styles_and_color_suppression() {
        let mut registry = ModuleRegistry::new();
        registry.register("path", Arc::new(PathModule));
        let context = ModuleContext {
            shell: Shell::Zsh,
            cwd: Some("./feat%done".into()),
            ..ModuleContext::default()
        };
        let source = "{path:red:s:[:]}";
        let plain = "[feat%%done]";
        let expected = if crate::style::global_no_color() {
            plain
        } else {
            "%{\x1b[31m%}[feat%%done]%{\x1b[0m%}"
        };
        assert_eq!(
            Template::new(source).render(&registry, &context).unwrap(),
            expected
        );
        assert_eq!(
            crate::render_template(source, &registry, &context, false).unwrap(),
            expected
        );
        assert_eq!(
            crate::render_template(source, &registry, &context, true).unwrap(),
            plain
        );
    }

    #[test]
    fn only_zsh_escapes_percent_signs_in_module_values() {
        let mut registry = ModuleRegistry::new();
        registry.register("path", Arc::new(PathModule));
        let source = "%n{path::s:%B[:]%b}%#";
        let template = Template::new(source);

        for (shell, expected) in [
            (Shell::Zsh, "%n%B[feat%%done%%%%]%b%#"),
            (Shell::Bash, "%n%B[feat%done%%]%b%#"),
            (Shell::None, "%n%B[feat%done%%]%b%#"),
        ] {
            let context = ModuleContext {
                shell,
                cwd: Some("./feat%done%%".into()),
                ..ModuleContext::default()
            };
            assert_eq!(template.render(&registry, &context).unwrap(), expected);
            assert_eq!(
                crate::render_template(source, &registry, &context, true).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn duplicate_singleton_is_rejected_before_rendering() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut registry = ModuleRegistry::new();
        registry.register(
            "test",
            Arc::new(CountingModule {
                calls: Arc::clone(&calls),
            }),
        );
        let template = Template::new("{test}{test}");

        let error = template
            .render(&registry, &ModuleContext::default())
            .expect_err("duplicate module should fail");

        assert!(matches!(
            error,
            PromptError::DuplicateModule(module) if module == "test"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
