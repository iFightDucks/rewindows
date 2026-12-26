//! Real answers, recorded from public time servers on 26 December 2026.
//!
//! `offset` and `margin` were worked out by a separate program in another language, and agreed
//! with Windows' own `w32tm`. The sending time was moved, so the clock here is made up.

pub struct Recorded {
    pub server: &'static str,
    pub nonce: u64,
    pub sent: u64,
    pub round_trip: u64,
    pub reply: &'static str,
    pub offset: i64,
    pub margin: i64,
}

impl Recorded {
    pub fn bytes(&self) -> Vec<u8> {
        (0..self.reply.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&self.reply[i..i + 2], 16).unwrap())
            .collect()
    }
}

pub const RECORDED: [Recorded; 6] = [
    Recorded {
        server: "Google",
        nonce: 0x6bd23e12112cd61f,
        sent: 0xeed9f47468f5c28f,
        round_trip: 74490500,
        reply: "240100ec0000000000000005474f4f47eed9f47491268d3e6bd23e12112cd61feed9f47491268d3feed9f47491268d41",
        offset: 119749252,
        margin: 37321543,
    },
    Recorded {
        server: "Microsoft",
        nonce: 0x2cdf5cd646092b82,
        sent: 0xeed9f47468f5c28f,
        round_trip: 58257000,
        reply: "1c0400e90000000800000292564d5450eed9f46ff0b5ea322cdf5cd646092b82eed9f47490b5c549eed9f47490b5f94b",
        offset: 126146649,
        margin: 39228268,
    },
    Recorded {
        server: "Apple",
        nonce: 0x83c80e4cb78b67d3,
        sent: 0xeed9f47468f5c28f,
        round_trip: 41265700,
        reply: "240206eb000020e30000004a11fd447deed9f44de9865d9083c80e4cb78b67d3eed9f4748d1ecd53eed9f4748d20ddf1",
        offset: 120634156,
        margin: 85978118,
    },
    Recorded {
        server: "NIST",
        nonce: 0x9da1f60886ea4dc7,
        sent: 0xeed9f47468b43958,
        round_trip: 262645900,
        reply: "1c010de300000010000000204e495354eed9f400000000009da1f60886ea4dc7eed9f474a806080aeed9f474a8061deb",
        offset: 116019733,
        margin: 131932649,
    },
    Recorded {
        server: "Netnod",
        nonce: 0x48787e9d71fbd18e,
        sent: 0xeed9f47483d70a3d,
        round_trip: 291363400,
        reply: "240100e7000000000000000250505300eed9f4730000000048787e9d71fbd18eeed9f474c9edc258eed9f474c9edcac0",
        offset: 128102716,
        margin: 145711966,
    },
    Recorded {
        server: "Meta",
        nonce: 0x3a483eababf6c59f,
        sent: 0xeed9f47468f5c28f,
        round_trip: 43317700,
        reply: "240100e000000000000000014d414133eed9f280000000003a483eababf6c59feed9f4748ccf2c00eed9f4748cd4a85f",
        offset: 118419195,
        margin: 21632254,
    },
];
