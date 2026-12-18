use fluent_bundle::{FluentArgs, FluentBundle, FluentResource};
use unic_langid::LanguageIdentifier;

pub struct Texts {
    bundle: FluentBundle<FluentResource>,
}

impl Texts {
    pub fn new(language: &str) -> Self {
        let (locale, source) = if language == "en" {
            ("en-US", include_str!("../../../locales/en-US.ftl"))
        } else {
            ("vi-VN", include_str!("../../../locales/vi-VN.ftl"))
        };
        let locale: LanguageIdentifier = locale
            .parse()
            .expect("built-in locale identifiers are valid");
        let resource =
            FluentResource::try_new(source.into()).expect("built-in Fluent translations are valid");
        let mut bundle = FluentBundle::new(vec![locale]);
        bundle
            .add_resource(resource)
            .expect("each locale has one resource");
        Self { bundle }
    }

    pub fn get(&self, id: &str) -> String {
        self.format(id, None)
    }
    pub fn with(&self, id: &str, args: &FluentArgs<'_>) -> String {
        self.format(id, Some(args))
    }

    fn format(&self, id: &str, args: Option<&FluentArgs<'_>>) -> String {
        self.bundle
            .get_message(id)
            .and_then(|message| message.value())
            .map(|pattern| {
                let mut errors = Vec::new();
                self.bundle
                    .format_pattern(pattern, args, &mut errors)
                    .into_owned()
            })
            .unwrap_or_else(|| id.to_owned())
    }
}
