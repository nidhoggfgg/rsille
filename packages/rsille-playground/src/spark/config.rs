use super::{relay_hits, CellSpan, Effect, Gesture, Hit};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table};

macro_rules! catalog {
    ($( $gesture:ident ($label:literal) => { $( $kind:ident: $name:literal ),+ } ),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
        pub(super) enum EffectKind {
            $( $( $kind, )+ )+
        }
        impl EffectKind {
            pub const ALL: &'static [Self] = &[$( $( Self::$kind, )+ )+];
            pub fn name(self) -> &'static str {
                match self { $( $( Self::$kind => $name, )+ )+ }
            }
            pub fn gesture(self) -> Gesture {
                match self { $( $( Self::$kind )|+ => Gesture::$gesture, )+ }
            }
        }
        impl Gesture {
            fn kinds(self) -> &'static [EffectKind] {
                match self { $( Self::$gesture => &[$( EffectKind::$kind, )+], )+ }
            }
            pub fn label(self) -> &'static str {
                match self { $( Self::$gesture => $label, )+ }
            }
        }
    };
}

catalog! {
    Type ("Typing") => { Ember: "ember", Fountain: "fountain", Relay: "relay", Scope: "scope" },
    Jump ("Long jump") => { Portals: "portals", Comet: "comet", Shadow: "shadow", Grapple: "grapple", Lightcycle: "lightcycle", ComicPanels: "comic-panels" },
    Complete ("Completion") => { Flipboard: "flipboard", Zipper: "zipper", Overprint: "overprint", Inkbrush: "inkbrush", TerrainScan: "terrain-scan", HardDrop: "hard-drop" },
    Backspace ("Backspace") => { Vortex: "vortex", Chomp: "chomp" },
    Delete ("Delete") => { Shatter: "shatter" },
    CutWord ("Cut word") => { Swallow: "swallow", Slash: "slash", GravityWell: "gravity-well", Rollup: "rollup" },
    Yank ("Yank / paste") => { Release: "release", Rejoin: "rejoin", GravityReturn: "gravity-return", Unroll: "unroll" },
    Space ("Space") => { Ripples: "ripples", Seismic: "seismic" },
    Step ("Cursor step") => { Chevron: "chevron" },
    History ("History") => { Pages: "pages", TapeSeek: "tape-seek", Etching: "etching", HardCut: "hard-cut", DitherDrift: "dither-drift" },
    Transpose ("Transpose") => { Crossing: "crossing", CubeTurn: "cube-turn" },
}

impl EffectKind {
    pub fn build(
        self,
        before: Option<CellSpan>,
        screen: &rsille_overlay::vt100::Screen,
        hits: &[Hit],
        older: bool,
        phase: f32,
        input_last: u16,
    ) -> Option<Effect> {
        let span = || before.as_ref()?.edit(screen, self.gesture());
        Some(match self {
            Self::ComicPanels => Effect::ComicPanels,
            Self::HardDrop => Effect::HardDrop(span()?),
            Self::Chomp => Effect::Chomp { phase: 0.0 },
            Self::Seismic => Effect::Seismic,
            Self::DitherDrift => {
                let (span, width) = before?.history_band(screen, input_last)?;
                Effect::DitherDrift { span, width, older }
            }
            Self::CubeTurn => Effect::CubeTurn(before?.transposed(screen)?),
            Self::Rollup | Self::Unroll => Effect::Roll {
                span: span()?,
                returning: self == Self::Unroll,
            },
            Self::TerrainScan => Effect::TerrainScan(span()?),
            Self::HardCut => {
                let (span, width) = before?.history_band(screen, input_last)?;
                Effect::HardCut { span, width, older }
            }
            Self::Lightcycle => Effect::Lightcycle,
            Self::Scope => {
                let latest = hits.last()?.when;
                Effect::Scope(
                    hits.iter()
                        .map(|h| latest.saturating_duration_since(h.when).as_secs_f32())
                        .collect(),
                )
            }
            Self::Ember => Effect::Ember,
            Self::Grapple => Effect::Grapple,
            Self::GravityWell | Self::GravityReturn => Effect::Gravity {
                span: span()?,
                returning: self == Self::GravityReturn,
            },
            Self::Inkbrush => Effect::Inkbrush(span()?),
            Self::Etching => {
                let (span, width) = before?.history_band(screen, input_last)?;
                Effect::Etching { span, width }
            }
            Self::Fountain => Effect::Fountain,
            Self::Relay => Effect::Relay(relay_hits(hits).iter().map(|h| h.col).collect()),
            Self::Portals => Effect::Portals,
            Self::Comet => Effect::Comet,
            Self::Shadow => Effect::Shadow,
            Self::Flipboard => Effect::Flipboard(span()?),
            Self::Zipper => Effect::Zipper(span()?),
            Self::Vortex => Effect::Vortex,
            Self::Shatter => Effect::Shatter,
            Self::Swallow => Effect::Swallow(span()?),
            Self::Release => Effect::Release(span()?),
            Self::Ripples => Effect::Ripples,
            Self::Chevron => Effect::Chevron,
            Self::Pages => Effect::Pages,
            Self::Slash => Effect::Slash(span()?),
            Self::Rejoin => Effect::Rejoin(span()?),
            Self::Overprint => Effect::Overprint(span()?),
            Self::TapeSeek => {
                let (span, width) = before?.history_band(screen, input_last)?;
                Effect::TapeSeek {
                    span,
                    width,
                    older,
                    phase,
                }
            }
            Self::Crossing => Effect::Crossing,
        })
    }
}

pub(super) fn path() -> io::Result<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".config")))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot locate the Spark config directory",
            )
        })?;
    Ok(config.join("rsille/spark.toml"))
}

fn document(path: &Path) -> io::Result<(DocumentMut, u16, bool)> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((DocumentMut::new(), 0, true)),
        Err(e) => return Err(e),
    };
    let doc = source.parse::<DocumentMut>().map_err(io::Error::other)?;
    if let Some(item) = doc.get("effects") {
        let effects = item
            .as_table_like()
            .ok_or_else(|| io::Error::other("expected an [effects] table"))?;
        for &kind in EffectKind::ALL {
            if effects
                .get(kind.name())
                .is_some_and(|value| value.as_bool().is_none())
            {
                return Err(io::Error::other(format!(
                    "effects.{} must be true or false",
                    kind.name()
                )));
            }
        }
    }
    let bottom_margin = match doc.get("bottom_margin") {
        None => 0,
        Some(item) => item
            .as_integer()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| {
                io::Error::other("bottom_margin must be an integer between 0 and 65535")
            })?,
    };
    let cover_output = match doc.get("cover_output") {
        None => true,
        Some(item) => item
            .as_bool()
            .ok_or_else(|| io::Error::other("cover_output must be true or false"))?,
    };
    Ok((doc, bottom_margin, cover_output))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Settings {
    pub bottom_margin: u16,
    pub cover_output: bool,
    pub overrides: BTreeMap<EffectKind, bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bottom_margin: 0,
            cover_output: true,
            overrides: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> io::Result<Self> {
        let (doc, bottom_margin, cover_output) = document(path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let mut overrides = BTreeMap::new();
        if let Some(table) = doc.get("effects").and_then(Item::as_table_like) {
            for &kind in EffectKind::ALL {
                if let Some(on) = table.get(kind.name()).and_then(Item::as_bool) {
                    overrides.insert(kind, on);
                }
            }
        }
        Ok(Self {
            bottom_margin,
            cover_output,
            overrides,
        })
    }

    pub fn enabled(&self, kind: EffectKind) -> bool {
        self.overrides.get(&kind).copied().unwrap_or(matches!(
            kind,
            EffectKind::Scope
                | EffectKind::Comet
                | EffectKind::Shadow
                | EffectKind::Grapple
                | EffectKind::Overprint
                | EffectKind::HardDrop
                | EffectKind::Vortex
                | EffectKind::Shatter
                | EffectKind::Slash
                | EffectKind::Rejoin
                | EffectKind::Ripples
                | EffectKind::Chevron
                | EffectKind::TapeSeek
                | EffectKind::Etching
                | EffectKind::HardCut
                | EffectKind::CubeTurn
        ))
    }

    pub fn choose(
        &self,
        gesture: Gesture,
        eligible: impl Fn(EffectKind) -> bool,
    ) -> Option<EffectKind> {
        let mut candidates = gesture
            .kinds()
            .iter()
            .copied()
            .filter(|&kind| self.enabled(kind) && eligible(kind));
        let count = candidates.clone().count();
        match count {
            0 => None,
            1 => candidates.next(),
            _ => candidates.nth(fastrand::usize(..count)),
        }
    }

    pub fn save_changes(&self, path: &Path, original: &Self) -> io::Result<()> {
        if self == original {
            return Ok(());
        }
        // Dotfile managers often symlink the config into a separate checkout.
        let target = if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            fs::canonicalize(path)?
        } else {
            path.to_owned()
        };
        let path = target.as_path();
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        // Serialize read/modify/rename across open pickers, including the first save.
        let directory = fs::File::open(dir)?;
        directory.lock()?;
        let (mut doc, _, _) = document(path)?;
        if self.bottom_margin != original.bottom_margin {
            let mut value = toml_edit::Value::from(i64::from(self.bottom_margin));
            if let Some(old) = doc.get("bottom_margin").and_then(Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            }
            doc["bottom_margin"] = Item::Value(value);
        }
        if self.cover_output != original.cover_output {
            let mut value = toml_edit::Value::from(self.cover_output);
            if let Some(old) = doc.get("cover_output").and_then(Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            }
            doc["cover_output"] = Item::Value(value);
        }
        if self.overrides != original.overrides {
            let effects = doc
                .entry("effects")
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .unwrap();
            for &kind in EffectKind::ALL {
                let setting = self.overrides.get(&kind);
                if setting != original.overrides.get(&kind) {
                    if let Some(&on) = setting {
                        let mut value = toml_edit::Value::from(on);
                        if let Some(old) = effects.get_mut(kind.name()).and_then(Item::as_value_mut)
                        {
                            *value.decor_mut() = old.decor().clone();
                            *old = value;
                        } else {
                            effects.insert(kind.name(), Item::Value(value));
                        }
                    } else {
                        effects.remove(kind.name());
                    }
                }
            }
        }
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        if let Ok(existing) = path.metadata() {
            file.as_file().set_permissions(existing.permissions())?;
        }
        file.write_all(doc.to_string().as_bytes())?;
        file.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_one_override_preserves_other_edits_and_dotfile_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfile");
        let path = dir.path().join("spark.toml");
        fs::write(&target, "[effects]\n# user preference\nripples = false\n").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let original = Settings::load(&path).unwrap();
        assert!(!original.enabled(EffectKind::Ripples));
        assert_eq!(original.bottom_margin, 0);
        assert!(original.cover_output);
        let mut first = original.clone();
        first.bottom_margin = 3;
        let mut second = original.clone();
        first.overrides.insert(EffectKind::Zipper, true);
        second.cover_output = false;
        second.overrides.insert(EffectKind::Ripples, true);
        first.save_changes(&path, &original).unwrap();
        second.save_changes(&path, &original).unwrap();
        let saved = Settings::load(&path).unwrap();
        assert_eq!(saved.bottom_margin, 3);
        assert!(!saved.cover_output);
        assert!(path.is_symlink());
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("# user preference"));
        assert!(saved.enabled(EffectKind::Zipper));
        assert!(saved.enabled(EffectKind::Ripples));
    }

    #[test]
    fn sparse_config_inherits_defaults_and_preserves_unknown_effects_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spark.toml");
        fs::write(&path, "[effects]\nshadow = false\nfuture_effect = true\n").unwrap();
        let original = Settings::load(&path).unwrap();
        assert!(!original.enabled(EffectKind::Shadow));
        for &kind in EffectKind::ALL {
            if kind != EffectKind::Shadow {
                assert_eq!(original.enabled(kind), Settings::default().enabled(kind));
            }
        }
        let mut edited = original.clone();
        edited.overrides.insert(EffectKind::Relay, true);
        edited.save_changes(&path, &original).unwrap();
        let (saved, _, cover_output) = document(&path).unwrap();
        assert!(cover_output);
        assert!(saved.get("cover_output").is_none());
        let effects = saved["effects"].as_table().unwrap();
        assert_eq!(effects.len(), 3);
        assert_eq!(effects["future_effect"].as_bool(), Some(true));
        assert_eq!(effects["shadow"].as_bool(), Some(false));
        assert_eq!(effects["relay"].as_bool(), Some(true));
    }

    #[test]
    fn invalid_config_reports_the_path_and_setting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spark.toml");
        fs::write(&path, "[effects]\nshadow = 'yes'").unwrap();
        let error = Settings::load(&path).err().unwrap().to_string();
        assert!(error.contains(path.to_str().unwrap()) && error.contains("effects.shadow"));

        fs::write(&path, "cover_output = 'yes'\n").unwrap();
        let error = Settings::load(&path).err().unwrap().to_string();
        assert!(error.contains(path.to_str().unwrap()) && error.contains("cover_output"));
    }
}
