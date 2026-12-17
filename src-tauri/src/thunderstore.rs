//! Mod catalog from Thunderstore (https://thunderstore.io/c/hollow-knight-silksong/).
//! The whole package list is small (about 2 MB), so it is downloaded once, kept
//! in memory, refreshed every few minutes, and searched locally.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, MutexGuard};

use crate::profiles::{self, LOADER};

const PACKAGES_URL: &str = "https://thunderstore.io/c/hollow-knight-silksong/api/v1/package/";
const MAX_AGE: Duration = Duration::from_secs(10 * 60);

pub struct Catalog {
    client: reqwest::Client,
    index: Mutex<Option<Index>>,
    /// Rendered READMEs, by "Owner-Name-Version" (a version's README never changes).
    readmes: Mutex<HashMap<String, String>>,
}

struct Index {
    mods: Vec<Mod>,
    by_name: HashMap<String, usize>,
    fetched: Instant,
}

struct Mod {
    summary: ModSummary,
    /// Name, owner, description and categories in lowercase, for searching.
    haystack: String,
    created: String,
    /// Shown in search: not deprecated or adult-only. Hidden packages can
    /// still be installed when another mod depends on them.
    listed: bool,
    deprecated: bool,
    donation_link: Option<String>,
    /// Newest first.
    versions: Vec<Version>,
}

/// What the UI shows for one mod or modpack.
#[derive(Clone, Serialize)]
pub struct ModSummary {
    full_name: String,
    name: String,
    owner: String,
    description: String,
    icon_url: String,
    version: String,
    downloads: u64,
    rating: u32,
    updated: String,
    categories: Vec<String>,
    page_url: String,
    is_modpack: bool,
    /// For modpacks: the names of the mods it installs (without the mod loader).
    contents: Vec<String>,
}

#[derive(Serialize)]
pub struct SearchPage {
    total: usize,
    items: Vec<ModSummary>,
}

/// Everything the mod page shows, except the README (fetched separately).
#[derive(Serialize)]
pub struct ModDetails {
    #[serde(flatten)]
    summary: ModSummary,
    created: String,
    website_url: String,
    donation_link: Option<String>,
    deprecated: bool,
    versions: Vec<VersionInfo>,
    /// What the newest version needs; for a modpack, the mods it installs.
    dependencies: Vec<DependencyInfo>,
}

#[derive(Serialize)]
pub struct VersionInfo {
    version: String,
    date: String,
    downloads: u64,
    file_size: u64,
    dependency_count: usize,
}

#[derive(Serialize)]
pub struct DependencyInfo {
    full_name: String,
    name: String,
    owner: String,
    icon_url: String,
    description: String,
    /// The version asked for.
    version: Option<String>,
    is_loader: bool,
    /// False if the package is no longer on Thunderstore.
    available: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Mods,
    Modpacks,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Downloads,
    Rating,
    Updated,
    Newest,
}

/// One version of a package, ready to download and install.
pub struct Release {
    pub full_name: String,
    pub owner: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon_url: String,
    pub dependencies: Vec<String>,
    pub download_url: String,
}

impl Catalog {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("totos-mod-loader/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .gzip(true)
            .build()
            .expect("failed to set up the HTTP client");
        Self {
            client,
            index: Mutex::new(None),
            readmes: Mutex::new(HashMap::new()),
        }
    }

    /// The mod page's data for `full_name` ("Owner-Name").
    pub async fn details(&self, full_name: &str) -> Result<ModDetails, String> {
        let guard = self.index().await?;
        let index = guard.as_ref().expect("index() fills it");
        let m = index
            .find(full_name)
            .ok_or_else(|| format!("{full_name} isn't on Thunderstore anymore."))?;
        let latest = m.versions.first();
        let dependencies = latest
            .map(|v| v.dependencies.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|reference| {
                let (dep_name, version) = split_ref(reference);
                let found = index.find(dep_name);
                DependencyInfo {
                    full_name: dep_name.to_owned(),
                    name: found.map_or_else(|| display_name(reference), |d| d.summary.name.clone()),
                    owner: found.map_or_else(
                        || dep_name.split_once('-').map_or("", |(o, _)| o).to_owned(),
                        |d| d.summary.owner.clone(),
                    ),
                    icon_url: found
                        .map(|d| d.summary.icon_url.clone())
                        .unwrap_or_default(),
                    description: found
                        .map(|d| d.summary.description.clone())
                        .unwrap_or_default(),
                    version: version.map(str::to_owned),
                    is_loader: profiles::is_loader(dep_name),
                    available: found.is_some(),
                }
            })
            .collect();
        Ok(ModDetails {
            summary: m.summary.clone(),
            created: m.created.clone(),
            website_url: latest.map(|v| v.website_url.clone()).unwrap_or_default(),
            donation_link: m.donation_link.clone(),
            deprecated: m.deprecated,
            versions: m
                .versions
                .iter()
                .map(|v| VersionInfo {
                    version: v.version_number.clone(),
                    date: v.date_created.clone(),
                    downloads: v.downloads,
                    file_size: v.file_size,
                    dependency_count: v.dependencies.len(),
                })
                .collect(),
            dependencies,
        })
    }

    /// A version's README as sanitized HTML, ready to show in the app.
    pub async fn readme(&self, full_name: &str, version: &str) -> Result<String, String> {
        let key = format!("{full_name}-{version}");
        if let Some(html) = self.readmes.lock().await.get(&key) {
            return Ok(html.clone());
        }
        // Only build URLs from names the catalog knows, never from raw input.
        let url = {
            let guard = self.index().await?;
            let index = guard.as_ref().expect("index() fills it");
            let m = index
                .find(full_name)
                .ok_or_else(|| format!("{full_name} isn't on Thunderstore anymore."))?;
            let v = m
                .versions
                .iter()
                .find(|v| v.version_number == version)
                .ok_or_else(|| format!("{full_name} has no version {version}."))?;
            let owner = &m.summary.owner;
            let name = full_name
                .strip_prefix(&format!("{owner}-"))
                .ok_or("Unexpected package name.")?;
            format!(
                "https://thunderstore.io/api/experimental/package/{owner}/{name}/{}/readme/",
                v.version_number
            )
        };

        #[derive(Deserialize)]
        struct Readme {
            markdown: Option<String>,
        }
        let readme: Readme = self
            .client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("Couldn't load the description: {e}"))?
            .json()
            .await
            .map_err(|e| format!("Couldn't load the description: {e}"))?;
        let html = crate::markdown::to_safe_html(&readme.markdown.unwrap_or_default());
        self.readmes.lock().await.insert(key, html.clone());
        Ok(html)
    }

    /// Mods or modpacks whose text contains every word of `query`, sorted, one page at a time.
    pub async fn search(
        &self,
        query: &str,
        kind: Kind,
        sort: SortOrder,
        offset: usize,
        limit: usize,
    ) -> Result<SearchPage, String> {
        let guard = self.index().await?;
        let index = guard.as_ref().expect("index() fills it");

        let modpacks = kind == Kind::Modpacks;
        let terms: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let mut hits: Vec<&Mod> = index
            .mods
            .iter()
            .filter(|m| m.listed && m.summary.is_modpack == modpacks)
            .filter(|m| terms.iter().all(|term| m.haystack.contains(term.as_str())))
            .collect();
        match sort {
            SortOrder::Downloads => hits.sort_by_key(|m| Reverse(m.summary.downloads)),
            SortOrder::Rating => hits.sort_by_key(|m| Reverse(m.summary.rating)),
            // Timestamps are ISO 8601 in UTC, so they sort correctly as text.
            SortOrder::Updated => hits.sort_by(|a, b| b.summary.updated.cmp(&a.summary.updated)),
            SortOrder::Newest => hits.sort_by(|a, b| b.created.cmp(&a.created)),
        }

        Ok(SearchPage {
            total: hits.len(),
            items: hits
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|m| m.summary.clone())
                .collect(),
        })
    }

    /// A package's display name, e.g. "Ultimate Easy Mode".
    pub async fn display_name(&self, full_name: &str) -> Result<String, String> {
        let guard = self.index().await?;
        let index = guard.as_ref().expect("index() fills it");
        index
            .find(full_name)
            .map(|m| m.summary.name.clone())
            .ok_or_else(|| format!("{full_name} isn't on Thunderstore."))
    }

    /// What to download so that `wanted` (each "Owner-Name" or "Owner-Name-Version")
    /// works in a profile that already has `installed`: the mod loader first when
    /// `need_loader`, then every dependency before the mods that use it.
    pub async fn plan(
        &self,
        wanted: &[String],
        installed: &HashSet<String>,
        need_loader: bool,
        reinstall_wanted: bool,
    ) -> Result<Vec<Release>, String> {
        let guard = self.index().await?;
        let index = guard.as_ref().expect("index() fills it");

        let mut plan = Vec::new();
        if need_loader {
            plan.push(index.release(LOADER, None)?);
        }
        let mut seen = installed.clone();
        // With `reinstall_wanted`, what was asked for is (re)installed at the asked
        // version, so the same call updates or switches versions. Dependencies are
        // kept if present either way.
        if reinstall_wanted {
            for package in wanted {
                seen.remove(split_ref(package).0);
            }
        }
        for package in wanted {
            let (full_name, version) = split_ref(package);
            index.visit(full_name, version, &mut seen, &mut plan)?;
        }
        Ok(plan)
    }

    /// Every package's versions (newest first), for checks that look up many packages.
    pub async fn all_versions(&self) -> Result<HashMap<String, Vec<String>>, String> {
        let guard = self.index().await?;
        let index = guard.as_ref().expect("index() fills it");
        Ok(index
            .mods
            .iter()
            .map(|m| {
                let versions = m
                    .versions
                    .iter()
                    .map(|v| v.version_number.clone())
                    .collect();
                (m.summary.full_name.clone(), versions)
            })
            .collect())
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self
            .client
            .get(url)
            // Big mods on slow connections need longer than the default.
            .timeout(Duration::from_secs(15 * 60))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("Download failed: {e}"))?;
        let bytes = response
            .bytes()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        Ok(bytes.to_vec())
    }

    /// The package list, downloaded again when it's older than `MAX_AGE`.
    /// Callers that arrive during a download wait for it instead of starting another.
    async fn index(&self) -> Result<MutexGuard<'_, Option<Index>>, String> {
        let mut guard = self.index.lock().await;
        if guard.as_ref().is_none_or(|i| i.fetched.elapsed() > MAX_AGE) {
            match self.fetch().await {
                Ok(fresh) => *guard = Some(fresh),
                Err(err) => match guard.as_mut() {
                    // Offline, or Thunderstore is down: keep the list we have and retry later.
                    Some(stale) => stale.fetched = Instant::now(),
                    None => return Err(err),
                },
            }
        }
        Ok(guard)
    }

    async fn fetch(&self) -> Result<Index, String> {
        let packages: Vec<Package> = self
            .client
            .get(PACKAGES_URL)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("Couldn't reach Thunderstore: {e}"))?
            .json()
            .await
            .map_err(|e| format!("Thunderstore sent something unexpected: {e}"))?;
        let mods: Vec<Mod> = packages.into_iter().filter_map(Mod::from_package).collect();
        let by_name = mods
            .iter()
            .enumerate()
            .map(|(i, m)| (m.summary.full_name.clone(), i))
            .collect();
        Ok(Index {
            mods,
            by_name,
            fetched: Instant::now(),
        })
    }
}

impl Index {
    fn find(&self, full_name: &str) -> Option<&Mod> {
        self.by_name.get(full_name).map(|&i| &self.mods[i])
    }

    /// `version` of a package, or its newest version if that one is gone (or none was asked for).
    fn release(&self, full_name: &str, version: Option<&str>) -> Result<Release, String> {
        let m = self
            .find(full_name)
            .ok_or_else(|| format!("{full_name} isn't on Thunderstore anymore."))?;
        let v = version
            .and_then(|wanted| m.versions.iter().find(|v| v.version_number == wanted))
            .or(m.versions.first())
            .ok_or_else(|| format!("{full_name} has no versions to download."))?;
        Ok(Release {
            full_name: m.summary.full_name.clone(),
            owner: m.summary.owner.clone(),
            name: m.summary.name.clone(),
            version: v.version_number.clone(),
            description: v.description.clone(),
            icon_url: v.icon.clone(),
            dependencies: v.dependencies.clone(),
            download_url: v.download_url.clone(),
        })
    }

    /// Adds `full_name` to `plan` after its dependencies, unless it's in `seen`.
    fn visit(
        &self,
        full_name: &str,
        version: Option<&str>,
        seen: &mut HashSet<String>,
        plan: &mut Vec<Release>,
    ) -> Result<(), String> {
        // The profile's own loader covers every BepInEx pack a mod might ask for.
        if profiles::is_loader(full_name) || !seen.insert(full_name.to_owned()) {
            return Ok(());
        }
        let release = self.release(full_name, version)?;
        for dependency in &release.dependencies {
            let (name, version) = split_ref(dependency);
            self.visit(name, version, seen, plan)?;
        }
        plan.push(release);
        Ok(())
    }
}

/// Splits "Owner-Name-1.2.3" into ("Owner-Name", Some("1.2.3")). Without a
/// version ("Owner-Name"), returns the whole string and `None`.
pub fn split_ref(reference: &str) -> (&str, Option<&str>) {
    match reference.rsplit_once('-') {
        Some((full_name, version))
            if full_name.contains('-') && version.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (full_name, Some(version))
        }
        _ => (reference, None),
    }
}

/// "Owner-Some_Mod-1.0.0" → "Some Mod".
fn display_name(reference: &str) -> String {
    let full_name = split_ref(reference).0;
    let name = full_name
        .split_once('-')
        .map_or(full_name, |(_, name)| name);
    name.replace('_', " ")
}

/// One entry of Thunderstore's v1 package list (only the fields we use).
#[derive(Deserialize)]
struct Package {
    name: String,
    owner: String,
    full_name: String,
    package_url: String,
    date_created: String,
    date_updated: String,
    rating_score: u32,
    is_deprecated: bool,
    has_nsfw_content: bool,
    #[serde(default)]
    donation_link: Option<String>,
    #[serde(default)]
    categories: Vec<String>,
    /// Newest first.
    versions: Vec<Version>,
}

#[derive(Deserialize)]
struct Version {
    version_number: String,
    description: String,
    icon: String,
    downloads: u64,
    download_url: String,
    #[serde(default)]
    date_created: String,
    #[serde(default)]
    website_url: String,
    #[serde(default)]
    file_size: u64,
    #[serde(default)]
    dependencies: Vec<String>,
}

impl Mod {
    fn from_package(p: Package) -> Option<Self> {
        let latest = p.versions.first()?;
        let name = p.name.replace('_', " ");
        let is_modpack = p
            .categories
            .iter()
            .any(|c| c.eq_ignore_ascii_case("Modpacks"));
        let contents = if is_modpack {
            latest
                .dependencies
                .iter()
                .filter(|d| !profiles::is_loader(split_ref(d).0))
                .map(|d| display_name(d))
                .collect()
        } else {
            Vec::new()
        };
        let categories: Vec<String> = p
            .categories
            .into_iter()
            .filter(|c| !c.starts_with("(Deprecated") && !c.eq_ignore_ascii_case("Modpacks"))
            .collect();
        let haystack = [
            name.as_str(),
            p.owner.as_str(),
            latest.description.as_str(),
            categories.join(" ").as_str(),
            contents.join(" ").as_str(),
        ]
        .join(" ")
        .to_lowercase();

        let summary = ModSummary {
            downloads: p.versions.iter().map(|v| v.downloads).sum(),
            description: latest.description.clone(),
            icon_url: latest.icon.clone(),
            version: latest.version_number.clone(),
            full_name: p.full_name,
            name,
            owner: p.owner,
            rating: p.rating_score,
            updated: p.date_updated,
            categories,
            page_url: p.package_url,
            is_modpack,
            contents,
        };
        Some(Mod {
            summary,
            haystack,
            created: p.date_created,
            listed: !p.is_deprecated && !p.has_nsfw_content,
            deprecated: p.is_deprecated,
            // Only web links, so the page never offers anything stranger to open.
            donation_link: p
                .donation_link
                .filter(|link| link.starts_with("https://") || link.starts_with("http://")),
            versions: p.versions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_package_references() {
        assert_eq!(
            split_ref("silksong_modding-BepInExPack_Silksong-1.0.3"),
            ("silksong_modding-BepInExPack_Silksong", Some("1.0.3"))
        );
        assert_eq!(split_ref("ebkr-r2modman"), ("ebkr-r2modman", None));
        assert_eq!(split_ref("Owner-3D_Thing"), ("Owner-3D_Thing", None));
        assert_eq!(
            display_name("momochi003-Pantheon_Of_Pharloom-1.3.2"),
            "Pantheon Of Pharloom"
        );
    }
}
