//! File-open events from a desktop platform, as URLs rather than command-line arguments.

use crate::CommandLine;
use url::Url;

impl CommandLine {
    /// Convert one event into a normal file-open request. Only absolute local file URLs
    /// are supported; URL paths are decoded once, without interpreting them as CLI options.
    /// An empty or entirely unsupported event must not activate the window or open anything.
    pub fn from_file_urls(urls: &[String]) -> Option<Self> {
        let files: Vec<_> = urls
            .iter()
            .filter_map(|text| {
                // A relative file URL would be normalized against the root by the URL parser.
                let (_, rest) = text.split_once(':')?;
                if !rest.starts_with('/') {
                    return None;
                }
                let url = Url::parse(text).ok()?;
                if url.scheme() != "file"
                    || url.host_str().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                    || url.path().contains("%00")
                {
                    return None;
                }
                let path = url.to_file_path().ok()?;
                path.is_absolute().then_some(path)
            })
            .collect();
        (!files.is_empty()).then_some(Self {
            files,
            ..Self::default()
        })
    }
}
