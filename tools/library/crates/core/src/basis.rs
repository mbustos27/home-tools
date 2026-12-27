//! Why an item may be held and shared: the "rights basis" every manifest row carries. `Unknown` is a legal value, so a row can be added before its check is done, but it is never quiet:
//! `verify` and `status` keep reporting it until someone settles it.
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Basis {
    PublicDomain,
    Cc0,
    CcBy,
    CcBySa,
    CcByNcSa,
    GovernmentWork,
    Odbl,
    Gfdl,
    Permission,
    Software,
    Unknown,
}

impl Basis {
    pub const ALL: [Basis; 11] = [
        Basis::PublicDomain,
        Basis::Cc0,
        Basis::CcBy,
        Basis::CcBySa,
        Basis::CcByNcSa,
        Basis::GovernmentWork,
        Basis::Odbl,
        Basis::Gfdl,
        Basis::Permission,
        Basis::Software,
        Basis::Unknown,
    ];

    /// The spelling in the manifest and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Basis::PublicDomain => "public-domain",
            Basis::Cc0 => "cc0",
            Basis::CcBy => "cc-by",
            Basis::CcBySa => "cc-by-sa",
            Basis::CcByNcSa => "cc-by-nc-sa",
            Basis::GovernmentWork => "government-work",
            Basis::Odbl => "odbl",
            Basis::Gfdl => "gfdl",
            Basis::Permission => "permission",
            Basis::Software => "software",
            Basis::Unknown => "unknown",
        }
    }

    pub fn parse(text: &str) -> Option<Basis> {
        Basis::ALL.into_iter().find(|b| b.as_str() == text)
    }

    /// One line for `library basis`: what the value claims, so nobody has to remember.
    pub fn meaning(self) -> &'static str {
        match self {
            Basis::PublicDomain => {
                "out of copyright where the user lives (US: published 1930 or earlier, or not renewed 1931-1963); the note says which and for which edition"
            }
            Basis::Cc0 => "the owner waived rights (Creative Commons Zero)",
            Basis::CcBy => "Creative Commons Attribution: keep the credit the license asks for",
            Basis::CcBySa => "Creative Commons Attribution-ShareAlike (Wikipedia, Stack Exchange): credit, and share alike",
            Basis::CcByNcSa => {
                "Creative Commons Attribution-NonCommercial-ShareAlike (some game wikis): credit, share alike, and no commercial use; fine for a personal library, not for selling or ad-funded sharing"
            }
            Basis::GovernmentWork => "a US federal government work, which carries no copyright",
            Basis::Odbl => "Open Database License (OpenStreetMap): credit, and share alike",
            Basis::Gfdl => "GNU Free Documentation License (ArchWiki, some older wiki text): credit and keep the license; the note says which version",
            Basis::Permission => "the owner allows mirroring in writing or on their site; the source says where",
            Basis::Software => "a program under an open-source license (GPL and the like), not content; the note names the license and version",
            Basis::Unknown => "not checked yet; reported on every run until settled",
        }
    }

    /// The words a reader sees on an item (the window, and what its search matches). Short and factual; `meaning` is the fuller sentence for the person keeping the library.
    pub fn label(self) -> &'static str {
        match self {
            Basis::PublicDomain => "Public domain (US)",
            Basis::Cc0 => "CC0 dedication",
            Basis::CcBy => "CC BY: credit required",
            Basis::CcBySa => "CC BY-SA: credit, share alike",
            Basis::CcByNcSa => "CC BY-NC-SA: non-commercial, share alike",
            Basis::GovernmentWork => "US government work",
            Basis::Odbl => "ODbL database licence",
            Basis::Gfdl => "GNU Free Documentation Licence",
            Basis::Permission => "Held with the owner's permission",
            Basis::Software => "Software under an open licence",
            Basis::Unknown => "Rights not confirmed",
        }
    }

    pub fn is_settled(self) -> bool {
        self != Basis::Unknown
    }
}

impl fmt::Display for Basis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_basis_round_trips_through_its_spelling() {
        for b in Basis::ALL {
            assert_eq!(Basis::parse(b.as_str()), Some(b));
            assert!(!b.meaning().is_empty());
            assert!(!b.label().is_empty());
        }
    }

    #[test]
    fn labels_are_distinct_so_a_label_never_stands_for_two_bases() {
        let mut labels: Vec<&str> = Basis::ALL.iter().map(|b| b.label()).collect();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), Basis::ALL.len());
    }

    #[test]
    fn only_exact_spellings_parse() {
        for bad in ["Public-Domain", "public domain", "publicdomain", "", "cc-by-nc", "free"] {
            assert_eq!(Basis::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn unknown_is_the_only_unsettled_basis() {
        assert_eq!(Basis::ALL.iter().filter(|b| !b.is_settled()).count(), 1);
        assert!(!Basis::Unknown.is_settled());
    }
}
