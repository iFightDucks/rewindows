//! Services of Windows that only serve one feature, and can go when nobody uses that.

use rw_core::swap::Piece;

pub struct Unused {
    pub piece: Piece,
    /// What stops working without it.
    pub only_for: &'static str,
}

pub const UNUSED: [Unused; 14] = [
    only("Spooler", "printing, on paper or to a PDF printer"),
    only("StiSvc", "scanners"),
    only("PhoneSvc", "phone calls through the PC"),
    only(
        "LanmanServer",
        "folders and printers that other PCs open on this one, and Docker Desktop",
    ),
    only(
        "SSDPSRV",
        "finding TVs, speakers and routers on the network",
    ),
    only("lmhosts", "the names of very old PCs and network drives"),
    only("RpcLocator", "very old programs in office networks"),
    only("sshd", "logging in to this PC through SSH"),
    only(
        "IpOverUsbSvc",
        "testing apps on a Windows device on a cable",
    ),
    only(
        "debugregsvc",
        "testing apps on other Windows devices, and SSH that came with developer mode",
    ),
    only(
        "lfsvc",
        "location: maps, weather, Find my device and Night light at sunset",
    ),
    only(
        "DusmSvc",
        "the data usage page in Settings, and data limits",
    ),
    only("PcaSvc", "offers to fix old programs that fail"),
    only(
        "InventorySvc",
        "checking the PC's programs before big Windows updates",
    ),
];

const fn only(service: &'static str, only_for: &'static str) -> Unused {
    let piece = Piece {
        name: service,
        service,
    };
    Unused { piece, only_for }
}

/// Windows doesn't care about capital letters in the names of services either.
pub fn find(name: &str) -> Option<&'static Unused> {
    UNUSED
        .iter()
        .find(|u| u.piece.service.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Listed as "switch off" too, but not possible with one simple switch: the first has a copy for
    /// every user who logs in, and the second belongs to `sshd` and is closed to everybody else.
    const NOT_THIS_WAY: [&str; 2] = ["cbdhsvc", "SshdBroker"];

    #[test]
    fn these_are_the_ones_the_plan_says() {
        let list = include_str!("../../../docs/services.csv");
        let mut planned: Vec<&str> = list
            .lines()
            .filter(|l| l.contains(",switch off,"))
            .map(|l| l.split(',').next().unwrap())
            .filter(|n| !NOT_THIS_WAY.contains(n))
            .collect();
        let mut ours: Vec<&str> = UNUSED.iter().map(|u| u.piece.service).collect();
        planned.sort();
        ours.sort();
        assert_eq!(ours, planned);
        // The name is also that of the file with the saved settings.
        assert!(UNUSED.iter().all(|u| u.piece.name == u.piece.service));
        assert!(UNUSED.iter().all(|u| !u.only_for.is_empty()));
    }

    #[test]
    fn capital_letters_do_not_matter() {
        assert_eq!(find("spooler").unwrap().piece.service, "Spooler");
        assert_eq!(find("SPOOLER").unwrap().piece.service, "Spooler");
        assert!(find("RpcSs").is_none());
        assert!(find("").is_none());
    }
}
