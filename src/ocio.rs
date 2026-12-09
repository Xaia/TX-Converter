use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcesVersion {
    V1_3,
    V1_0_3,
    Unknown,
}

impl AcesVersion {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::V1_3 => "1.3+",
            Self::V1_0_3 => "1.0.3",
            Self::Unknown => "unknown",
        }
    }
}

/// Reads up to the first 500 lines of an `.ocio` configuration file and detects
/// whether it uses ACES 1.3+ (OCIO v2 studio/CG configs) or legacy ACES 1.0.3 naming.
pub fn detect_aces_version(config_path: Option<&str>) -> AcesVersion {
    let Some(path_str) = config_path.filter(|s| !s.trim().is_empty()) else {
        return AcesVersion::Unknown;
    };
    let path = Path::new(path_str);
    if !path.is_file() {
        return AcesVersion::Unknown;
    }

    let Ok(file) = File::open(path) else {
        return AcesVersion::Unknown;
    };
    let reader = BufReader::new(file);

    const V13_MARKERS: &[&str] = &[
        "ocio_profile_version: 2.2",
        "ocio_profile_version: 2.3",
        "ocio_profile_version: 2.4",
        "aces 1.3",
        "aces 2.0",
        "aces 1.1",
        "aces 1.0 - sdr video",
    ];

    const V10_MARKERS: &[&str] = &[
        "an aces config generated from python",
        "aces - aces2065-1",
        "output - rec.709",
    ];

    for line in reader.lines().take(500).map_while(Result::ok) {
        let check = line.trim().to_ascii_lowercase();
        if V13_MARKERS.iter().any(|m| check.contains(m)) {
            return AcesVersion::V1_3;
        }
        if V10_MARKERS.iter().any(|m| check.contains(m)) {
            return AcesVersion::V1_0_3;
        }
    }

    AcesVersion::Unknown
}

/// Source and destination OCIO color space names for Arnold / RenderMan OIIO / txmake.
pub fn ocio_conversion_pair(
    color_space: crate::classifier::ColorSpace,
    aces_version: AcesVersion,
) -> Option<(&'static str, &'static str)> {
    use crate::classifier::ColorSpace;

    match color_space {
        ColorSpace::LinSrgb => match aces_version {
            AcesVersion::V1_3 => Some(("Linear Rec.709 (sRGB)", "ACEScg")),
            AcesVersion::V1_0_3 | AcesVersion::Unknown => Some(("lin_srgb", "ACES - ACEScg")),
        },
        ColorSpace::SrgbTexture => match aces_version {
            AcesVersion::V1_3 => Some(("sRGB - Texture", "ACEScg")),
            AcesVersion::V1_0_3 | AcesVersion::Unknown => Some(("srgb_texture", "ACES - ACEScg")),
        },
        ColorSpace::Raw | ColorSpace::Acescg => None,
    }
}

/// Source and destination OCIO color space names for Houdini `imaketx`.
pub fn houdini_ocio_conversion_pair(
    color_space: crate::classifier::ColorSpace,
    aces_version: AcesVersion,
) -> Option<(&'static str, &'static str)> {
    use crate::classifier::ColorSpace;

    match color_space {
        ColorSpace::LinSrgb => {
            let src = if aces_version == AcesVersion::V1_3 {
                "Linear Rec.709 (sRGB)"
            } else {
                "lin_srgb"
            };
            Some((src, "ACEScg"))
        }
        ColorSpace::SrgbTexture => {
            let src = if aces_version == AcesVersion::V1_3 {
                "sRGB - Texture"
            } else {
                "srgb_texture"
            };
            Some((src, "ACEScg"))
        }
        ColorSpace::Raw | ColorSpace::Acescg => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn detects_aces_13() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("config.ocio");
        fs::write(&p, "ocio_profile_version: 2.2\nname: ACES 1.3 Studio\n").unwrap();
        assert_eq!(detect_aces_version(p.to_str()), AcesVersion::V1_3);
    }

    #[test]
    fn detects_aces_103() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("config.ocio");
        fs::write(&p, "ocio_profile_version: 1\ndescription: An ACES config generated from python\n").unwrap();
        assert_eq!(detect_aces_version(p.to_str()), AcesVersion::V1_0_3);
    }

    #[test]
    fn unknown_when_missing() {
        assert_eq!(detect_aces_version(None), AcesVersion::Unknown);
        assert_eq!(
            detect_aces_version(Some("/nonexistent/config.ocio")),
            AcesVersion::Unknown
        );
    }
}
