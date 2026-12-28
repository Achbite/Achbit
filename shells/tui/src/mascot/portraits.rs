//! Silhouettes for 6 × 4 reply icons and 16 × 12 picker portraits.
//! o, s, h sample the coat, shade and highlight from each original sprite.
//! X and p are the eyes / nose and blush. A dot leaves the terminal transparent.

pub(super) struct Portrait {
    pub colors: [[u8; 3]; 3],
    pub stamp: [&'static [u8; 6]; 4],
    pub preview: [&'static [u8; 16]; 12],
}

pub(super) const FEIWAN: Portrait = Portrait {
    colors: [[227, 121, 125], [181, 74, 88], [255, 179, 169]],
    stamp: [b".hooo.", b"oXooXo", b"soooos", b".o.os."],
    preview: [
        b".....oooooo.....",
        b"...oohhooooos...",
        b"..oohhooooooos..",
        b"..ooooooooooos..",
        b"..oooXooooXoos..",
        b"..oooXooooXoos..",
        b"o.ooppooooppos.o",
        b"soooooooooooooss",
        b".ssosoooooososs.",
        b"...os.oo.os.os..",
        b"..os..os.os..so.",
        b"......s..so.....",
    ],
};

pub(super) const JIANGYUAN: Portrait = Portrait {
    colors: [[183, 89, 99], [130, 49, 62], [236, 147, 144]],
    stamp: [b".oooo.", b"XXXXXX", b"shXXhs", b".s.ss."],
    preview: [
        b".....oooooo.....",
        b"...ooooooooos...",
        b"...oohhooooos...",
        b"...ohooooooos...",
        b"...ooooooooos...",
        b"..XXXXXXXXXXXX..",
        b"o.XhhhXooXhhhX.o",
        b"soXhhXXssXXhhXos",
        b".osXXooooooXXso.",
        b"..sss.oo.os.sss.",
        b"....o.os.os.o...",
        b"......so.so.....",
    ],
};

pub(super) const AHUANG: Portrait = Portrait {
    colors: [[243, 172, 85], [173, 88, 53], [249, 216, 176]],
    stamp: [b"o....o", b"soooos", b"oXooXo", b".hhXh."],
    preview: [
        b"..o..........o..",
        b"..oo........oo..",
        b"..oso......oso..",
        b"..osooooooooso..",
        b"..oooooooooooo..",
        b".oooooooooooooo.",
        b".oooXooooooXooo.",
        b".oooXohhhhoXooo.",
        b".oohhhXXXXhhhoo.",
        b"..ohhhhXXhhhho..",
        b"...shhhhhhhhs...",
        b".....shhhs......",
    ],
};

pub(super) const SIXI: Portrait = Portrait {
    colors: [[145, 120, 108], [89, 64, 57], [224, 193, 164]],
    stamp: [b".s....", b".oohos", b"oXooXs", b".hXhh."],
    preview: [
        b"...s............",
        b"..sos.....sss...",
        b"..soos...sooss..",
        b"..shooooooossss.",
        b"..ooooosooossss.",
        b".oohhoosoohhsss.",
        b".oooXoosoXoosss.",
        b".oooXhhhhXooss..",
        b".oohhXXXhhhhos..",
        b"..ohhhXhhhhho...",
        b"...shhXhhhs.....",
        b".....sssss......",
    ],
};

pub(super) const HUAJUAN: Portrait = Portrait {
    colors: [[250, 226, 194], [151, 81, 61], [203, 170, 132]],
    stamp: [b".sooo.", b"sssoos", b"sXooXs", b".ooXo."],
    preview: [
        b"....ssssoooo....",
        b"..sssssooooooo..",
        b".sssssoooooooss.",
        b"sssssoooooooosss",
        b"ssssoooooooossss",
        b"sssXssoooooXosss",
        b"sssXssoooooXosss",
        b"ssoooooXXoooooss",
        b".sooooXXXXoooos.",
        b"..hooooXXooooh..",
        b"...hooooppooh...",
        b".....hhhhhh.....",
    ],
};
