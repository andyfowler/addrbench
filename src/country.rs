//! Country paths shared by the HTTP reader and legacy raw-answer reader.
use std::collections::HashMap;
use std::sync::LazyLock;
pub const PATHS: [&str; 4] =
    ["components.country", "address.country_code", "properties.countrycode", "properties.country_a"];

// ISO 3166-1 alpha-2 followed by alpha-3 (Debian iso-codes), plus Kosovo.
const PAIRS: &str = "AWABW AFAFG AOAGO AIAIA AXALA ALALB ADAND AEARE ARARG AMARM ASASM AQATA TFATF AGATG AUAUS ATAUT
AZAZE BIBDI BEBEL BJBEN BQBES BFBFA BDBGD BGBGR BHBHR BSBHS BABIH BLBLM BYBLR BZBLZ BMBMU BOBOL
BRBRA BBBRB BNBRN BTBTN BVBVT BWBWA CFCAF CACAN CCCCK CHCHE CLCHL CNCHN CICIV CMCMR CDCOD CGCOG
CKCOK COCOL KMCOM CVCPV CRCRI CUCUB CWCUW CXCXR KYCYM CYCYP CZCZE DEDEU DJDJI DMDMA DKDNK DODOM
DZDZA ECECU EGEGY ERERI EHESH ESESP EEEST ETETH FIFIN FJFJI FKFLK FRFRA FOFRO FMFSM GAGAB GBGBR
GEGEO GGGGY GHGHA GIGIB GNGIN GPGLP GMGMB GWGNB GQGNQ GRGRC GDGRD GLGRL GTGTM GFGUF GUGUM GYGUY
HKHKG HMHMD HNHND HRHRV HTHTI HUHUN IDIDN IMIMN ININD IOIOT IEIRL IRIRN IQIRQ ISISL ILISR ITITA
JMJAM JEJEY JOJOR JPJPN KZKAZ KEKEN KGKGZ KHKHM KIKIR KNKNA KRKOR KWKWT LALAO LBLBN LRLBR LYLBY
LCLCA LILIE LKLKA LSLSO LTLTU LULUX LVLVA MOMAC MFMAF MAMAR MCMCO MDMDA MGMDG MVMDV MXMEX MHMHL
MKMKD MLMLI MTMLT MMMMR MEMNE MNMNG MPMNP MZMOZ MRMRT MSMSR MQMTQ MUMUS MWMWI MYMYS YTMYT NANAM
NCNCL NENER NFNFK NGNGA NINIC NUNIU NLNLD NONOR NPNPL NRNRU NZNZL OMOMN PKPAK PAPAN PNPCN PEPER
PHPHL PWPLW PGPNG PLPOL PRPRI KPPRK PTPRT PYPRY PSPSE PFPYF QAQAT REREU ROROU RURUS RWRWA SASAU
SDSDN SNSEN SGSGP GSSGS SHSHN SJSJM SBSLB SLSLE SVSLV SMSMR SOSOM PMSPM RSSRB SSSSD STSTP SRSUR
SKSVK SISVN SESWE SZSWZ SXSXM SCSYC SYSYR TCTCA TDTCD TGTGO THTHA TJTJK TKTKL TMTKM TLTLS TOTON
TTTTO TNTUN TRTUR TVTUV TWTWN TZTZA UGUGA UAUKR UMUMI UYURY USUSA UZUZB VAVAT VCVCT VEVEN VGVGB
VIVIR VNVNM VUVUT WFWLF WSWSM YEYEM ZAZAF ZMZMB ZWZWE XKXKX";
pub fn code(raw: &str) -> Option<&'static str> {
    static CODES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
        PAIRS
            .split_whitespace()
            .flat_map(|pair| {
                let (two, three) = pair.split_at(2);
                [(two, two), (three, two)]
            })
            .collect()
    });
    CODES.get(raw.trim().to_ascii_uppercase().as_str()).copied()
}

#[cfg(test)]
mod tests {
    use crate::adapter::{Reading, http::read_answer};
    #[test]
    fn selected_candidate_supplies_the_country() {
        let mut reading: Reading = toml::from_str("results='results'\nlat='lat'\nlon='lon'").unwrap();
        let body =
            r#"{"query":{"country":"CA"},"results":[{"lat":1,"lon":2,"components":{"country":"us"},"custom":"DEU"}]}"#;
        assert_eq!(read_answer(&reading, 200, body).country.as_deref(), Some("US"));
        reading.country = Some("custom".into());
        assert_eq!(read_answer(&reading, 200, body).country.as_deref(), Some("DE"));
        assert!(read_answer(&reading, 200, &body.replace("DEU", "ZZ")).country.is_none());
    }
}
