//! What a map of the world is drawn from, and which countries a point is in.
//!
//! Made with Natural Earth 5.2, which is in the public domain (naturalearthdata.com): the land of `ne_110m_land`, the
//! bands of `ne_10m_time_zones`, the borders of `ne_10m_admin_0_map_units` and the cities of `ne_10m_populated_places`.
//! The lines are simplified, the borders to 0.015 degrees between two countries and to at most 0.15 along a coast. Of the
//! cities only those are here whose time zone is another than that of the nearest city of `zone.tab` in their country.
//!
//! Each line is in Google's Encoded Polyline format, with tenths of a degree for what is drawn and hundredths for the
//! rest. An entry begins with `!`, and a new line means nothing.

use std::sync::LazyLock;

/// A point on Earth, in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// To the north.
    pub latitude: f32,
    /// To the east.
    pub longitude: f32,
}

/// An area with its holes. A point is in it when it is in an odd number of the rings, so it is filled by that rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// Its outline and then the holes. The last point of each goes on to the first. None crosses the 180th meridian.
    pub rings: Vec<Vec<Place>>,
}

impl Place {
    fn flat(self) -> [f64; 2] {
        [self.longitude.into(), self.latitude.into()]
    }

    /// More for two that are nearer to each other on the globe, up to 1.
    pub(crate) fn nearness(self, other: Self) -> f64 {
        let on_the_globe = |place: Self| {
            let (north, east) = (f64::from(place.latitude).to_radians(), f64::from(place.longitude).to_radians());
            [north.cos() * east.cos(), north.cos() * east.sin(), north.sin()]
        };
        on_the_globe(self).into_iter().zip(on_the_globe(other)).map(|(one, other)| one * other).sum()
    }
}

impl Shape {
    fn read(rings: &str, unit: f32) -> Self {
        let place = |(x, y): (i32, i32)| Place { latitude: y as f32 / unit, longitude: x as f32 / unit };
        Self { rings: rings.split(' ').map(|ring| points(ring).map(place).collect()).collect() }
    }

    fn contains(&self, place: Place) -> bool {
        let sides = self.rings.iter().flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)));
        sides.filter(|(from, to)| is_crossed(place.flat(), from.flat(), to.flat())).count() % 2 == 1
    }
}

/// The land of the world.
pub fn land() -> &'static [Shape] {
    static ALL: LazyLock<Vec<Shape>> = LazyLock::new(|| entries(LAND).map(|rings| Shape::read(rings, 10.)).collect());
    &ALL
}

/// Where the clocks are as in a zone: the areas with its [`standard`](crate::Offset::standard) offset, and the one that
/// its city is in, which is there also when its country has changed its time since the map was made.
pub fn band(city: Place, standard: i32) -> Vec<&'static Shape> {
    static ALL: LazyLock<Vec<(i32, Shape)>> = LazyLock::new(|| {
        let read = |entry: &'static str| {
            let (minutes, rings) = entry.split_once(' ')?;
            Some((minutes.parse::<i32>().ok()? * 60, Shape::read(rings, 10.)))
        };
        entries(BANDS).filter_map(read).collect()
    });
    ALL.iter().filter(|(offset, shape)| *offset == standard || shape.contains(city)).map(|(_, shape)| shape).collect()
}

/// The countries that a point is in, by their two letters. Two where the simplified outlines overlap. A point that is in
/// none, but as near to a coast as those can be wrong, is in the nearest one.
pub(crate) fn countries_at(place: Place) -> Vec<&'static str> {
    /// In hundredths of a degree, about 33 km.
    const NEAR: f64 = 30.;
    let [east, north] = place.flat();
    let at = [((east + 180.).rem_euclid(360.) - 180.) * 100., north * 100.];
    let narrow = north.to_radians().cos();
    let mut inside: Vec<&str> = Vec::new();
    let mut nearest = (NEAR, "");
    for entry in entries(BORDERS) {
        let Some((codes, line)) = entry.split_once(' ') else { continue };
        let line = || points(line).map(|(x, y)| [f64::from(x), f64::from(y)]);
        let mut is_odd = false;
        for (from, to) in line().zip(line().skip(1)) {
            is_odd ^= is_crossed(at, from, to);
            let far = distance(at, from, to, narrow);
            if far < nearest.0 {
                nearest = (far, codes);
            }
        }
        for code in codes.split(',').filter(|_| is_odd) {
            match inside.iter().position(|other| *other == code) {
                Some(there) => drop(inside.swap_remove(there)),
                None => inside.push(code),
            }
        }
    }
    if inside.is_empty() { nearest.1.split(',').filter(|code| !code.is_empty()).collect() } else { inside }
}

/// Cities with the names of their time zones, for the parts of a country that are nearer to the city of another one.
pub(crate) fn cities() -> &'static [(&'static str, Place)] {
    static ALL: LazyLock<Vec<(&str, Place)>> = LazyLock::new(|| {
        let read = |entry: &'static str| {
            let (zone, places) = entry.split_once(' ')?;
            Some(
                points(places)
                    .map(move |(x, y)| (zone, Place { latitude: y as f32 / 100., longitude: x as f32 / 100. })),
            )
        };
        entries(CITIES).filter_map(read).flatten().collect()
    });
    &ALL
}

/// Whether a line from a point to the east crosses a side.
fn is_crossed([x, y]: [f64; 2], from: [f64; 2], to: [f64; 2]) -> bool {
    (from[1] > y) != (to[1] > y) && x < (to[0] - from[0]) * (y - from[1]) / (to[1] - from[1]) + from[0]
}

/// How far a point is from a side, where a degree to the east is only so much of one to the north.
fn distance(at: [f64; 2], from: [f64; 2], to: [f64; 2], narrow: f64) -> f64 {
    let from = [(from[0] - at[0]) * narrow, from[1] - at[1]];
    let side = [(to[0] - at[0]) * narrow - from[0], to[1] - at[1] - from[1]];
    let long = side[0] * side[0] + side[1] * side[1];
    let along = if long > 0. { (-(from[0] * side[0] + from[1] * side[1]) / long).clamp(0., 1.) } else { 0. };
    (from[0] + along * side[0]).hypot(from[1] + along * side[1])
}

fn entries(text: &'static str) -> impl Iterator<Item = &'static str> {
    text.split('!').skip(1).map(str::trim_end)
}

/// The points of a line, as whole numbers to the east and the north.
fn points(line: &str) -> impl Iterator<Item = (i32, i32)> {
    let mut letters = line.bytes().filter(|letter| *letter != b'\n').map(|letter| i32::from(letter) - 63);
    let mut number = move || {
        let (mut all, mut shift) = (0, 0);
        loop {
            let part = letters.next()?;
            all |= (part & 31) << shift;
            shift += 5;
            if part < 32 {
                return Some(if all & 1 == 1 { !(all >> 1) } else { all >> 1 });
            }
        }
    };
    let (mut x, mut y) = (0, 0);
    std::iter::from_fn(move || {
        y += number()?;
        x += number()?;
        Some((x, y))
    })
}

/// The time zone, and its cities.
const CITIES: &str = r"!Africa/Ceuta s{ElQ!Africa/Kinshasa uLkkC|e@hQ!Africa/Lubumbashi xc@_kCau@s_@B~VjHd@va@rQ!America/Araguaina fhArqH
!America/Argentina/Buenos_Aires hoEnwJvm@fP{SwE!America/Argentina/Catamarca t}GzdLaO_N!America/Argentina/Cordoba |lEdz
Jia@oI~@~_@l`@NUmc@h@lJ!America/Argentina/Salta lrFjhLqMoVgsABjQhI{JjA!America/Bahia zjAfxGcPki@zJxUbh@sNmm@bDnVfHgS_Q
!America/Belem ~LltHy@dGkKl@!America/Boise unGd{TuIrJ!America/Campo_Grande |`CfbI}EgB!America/Cancun srBzfP
!America/Chicago ykE|{QikAcUrf@yQ|^kToOGdOj}AyaAgsAjf@gDuv@tx@hi@ut@rMyEow@ltAxc@cNul@jQpRmtAf_Ah{Auz@yKuVnSvN{wAzwA`w
A_fB}gAzmBqe@uJveB!America/Chihuahua c}DlaTe@wG!America/Cuiaba fbBreIkd@xUf`@nTo^P!America/Denver {}FpzTnb@a`@yaAzJhu@
n^sj@u_AmPfbAfsAez@kEgG}lAqA`W`b@oXaVxJxp@dmAsz@g_@ve@!America/Detroit okGlvOcUgGjZbLqOeDcJdJ~CeA!America/Edmonton suH
d`Uea@hd@ml@oZvoApG!America/Fortaleza bc@f{EmSlw@t[uy@TvZqI`r@nK_Hy@q~@!America/Hermosillo c}DhlTlUC
!America/Indiana/Indianapolis w_G`sOwB~EzF|B|DhBgAwN!America/Kentucky/Monticello uiEhwN!America/Los_Angeles ohHn{Vlq@s
Naj@oP|a@{Fh]yD`Fk@yz@bZtgAeT!America/Maceio leA`iFoH{C!America/Manaus hOraJjg@piA_h@cO!America/Mazatlan meCnnSaUji@gM
zBrD{U!America/Menominee k}GjeP_CbL!America/Merida qsBz|PoN}U|Nb[!America/Mexico_City e`CxdSnWs~@sVxY]vo@cG{e@mF~VaByL
~HkNr[gi@wDfJyc@n~@!America/Monterrey kjCtbRsVtAxKxf@bGwb@gL}CCra@!America/New_York e`DltNup@zXio@uOlMfPdTic@g@|_@mb@i
AlU|DyOmA|`AeHkj@~GkOVnj@iYeClK~GmDhMfW!America/Nome uoIxo_@!America/Nuuk meMz}I!America/Phoenix }zExgUkD}J~SnNiJ}@aCr
@!America/Porto_Velho nnAvvJ!America/Recife ry@d|FaBaXiGkHbBxX!America/Regina kwIbqSzJxA!America/Resolute wfLpnUeDawB
!America/Santarem l`@~qHkXmFlA~NbO~`@aBcf@qBzN!America/Sao_Paulo ngBbsH~u@t_@gTsRaP{eAnDx~@}Zmj@|^lq@{SjFt@ikAuGjbA
!America/St_Johns }pH`iJrGrF!America/Swift_Current iqItdTfK_J!America/Toronto wcHh|LaIroBmA{yC!America/Vancouver {vHvi
VcXpSvZia@!America/Winnipeg m{ItbR!Asia/Almaty gkGyhMm`@lAp`@jH!Asia/Aqtobe ocHm`KlOw^gGtO!Asia/Gaza khEi{E
!Asia/Irkutsk miJm`SzK~[za@{s@eHiF!Asia/Jakarta kUqgRlhA_}Aw\eFiGhu@nh@mw@wBP{d@ptA!Asia/Jayapura fVg`Xe[fD
!Asia/Kamchatka gpJuf^!Asia/Krasnoyarsk ymJkjRmrAaT`bBfi@!Asia/Magadan wrHi}ZeOOmcAg^dDcdAloAnjBxAyC!Asia/Makassar sSe
~UzfAjSxAiDg`@~BuPaOkKco@!Asia/Nicosia gyEgqE!Asia/Novosibirsk ynIsfNiHxK!Asia/Omsk izI}|LiG}Q!Asia/Pontianak xL}fUxC}
AkW||@!Asia/Qyzylorda ufGwsLoc@wDp\|NTyL!Asia/Sakhalin ymIm|ZtO|CfNL}LovA_c@~nB!Asia/Shanghai k`FugSssAgtA``CvlDk}@sbA
!Asia/Tashkent syF}fL!Asia/Ulaanbaatar kwHm~PpEfLjF}i@!Asia/Urumqi {wFkeR`aAzy@!Asia/Vladivostok ymHokYgBe_@a`AmQwr@rt
@~k@Rtl@ue@!Asia/Yakutsk eyHa|WukAxsAjeA`_@e~B_|Bj]ba@e_@`y@!Asia/Yekaterinburg sbImwIgz@oqBni@x{BnInFaTmjBsy@cRiEzc@
!Australia/Adelaide lkFynZeU`@vKa@kYlk@!Australia/Brisbane phB_n[vMiExJ{McFzDl_As]}z@btA!Australia/Darwin bsCwcY
!Australia/Lindeman ~eBcl[!Australia/Melbourne ttEmwZrLgSAuDdAtXdIvBwQeKtIe@!Australia/Perth foB}zVuLsg@
!Australia/Sydney j`Fgu[gl@yf@tl@jt@ud@kFlGuj@{DxF_D}F!Europe/Berlin {oHox@zChG!Europe/Kyiv _kHmkFlEpc@XgTeHbz@
!Europe/Madrid yhFjd@hCwHtBlEeH}Z!Europe/Moscow gfHewFeaAbfAhQ}tCpt@tq@kr@st@}oAceA!Europe/Simferopol mbHwjE~FnV}DmJ
!Pacific/Auckland x}Gqh`@
";

/// Each area by its rings.
const LAND: &str = r"!~p@fd@RJAtAEVEJ@wAOY!tp@nbB@d@EXMXGKBe@Ja@!vo@f[HYJGPCJ~@FnA?n@GXGCEi@EQ_@m@Cg@!|l@vjABYCWDJDPAZERGC!|l@nmAF_@Cd@CZEM
!|k@z|@BUAUHK?zACRGHCK!jk@xi@FCNHDl@?XGIDl@ENG?Ic@?UIEWAIIAQFK!bg@rc@BFCN@NHZDHF@F?DIBL@PTb@FBLQH_@VQDIFEPAVMH@LVBXLTD
\JlAFN@bCFEB]DUDKDTA`@DZN@DWFCFW@k@PcBFaBLgAN]Q{AKkA?q@FyAGKE[As@SaEMVE?BtBGDOACIG}@Ko@GQK_CScBKc@GECTGGGMM}@GOIICM?WF
I?WG?GI@UFE@WEq@?UFIEUOkBEOEKBOASNYCWGGCS?YFGGOAcABk@JUCU?cAOaBEOQUBSDGBQ?SJ[EUGEIg@Ei@Mo@@QK_@?QCQGAEQGu@Be@BOHAJ[@WJ
]?SKa@Hw@?g@TOB?H@Jb@FA?WFBNRDO@WCUOQKWOOGiAOOGMGc@GKEY@SCe@@UEMMINOBQAyAD_@Ey@@S_@}@F[Pg@@e@Ei@K]?WCMBOJW?UHe@@WAUK[A
QBg@Ac@Bc@Gg@CoAQEDKFCNMBQCoB@o@DMFBDKHk@HiA?UEMNq@Bo@FIBUFO@U@{AJ_ADMF@^b@@XFJBXFHLZLJP@TW@e@HGD`A@d@HPHBLPFYFILi@Jy@
Dm@HIBy@FQCw@HoAhB??~_FiB?KQFc@G[F]G]Cy@L{@HeBDkAEy@BuADo@KkBGCAlAC`AGNCt@ICMMIBC^GNE\@o@Cm@D]KcAGOGFIt@ErBGLMh@UDF[Ca
AFOA_@OiAA]G?GFEECYDKGu@Au@MiA@]A[Bu@C[Bw@?uA?[Ik@BYIm@R_@ESFWFq@Eu@FuAGIMVAVGJUJD{ADSFG?[GmABSAYMQFOBUAYFOFiAOWFSA[BS
FMAYIi@GmACQEKIEGB]VG?GAOOGCODGGYu@GGKW?SEKE]KYAOBKFF!r`@ji@J[D[HH?PEJFDDNATENARKXIRWZXgAIIMEGS@M!|^rc@HODBDZGFHPIHKWD
O!`^}j@@^K?KCDMBQBA!nX{yADSEY@KVADFN@EDLLAPOJM@OJI?!pXckBFCGOFCH?^\HG?NDN`@PLX?PEJATEBOISYCKQ_@IKMIEEICIM!rUclBRMMADGN
CDO@KGK@I\HANDDHAZRFNE@AFOIKDGTGAEMOAK?QFYVMH?GHKDM!zLmgBBFMVYXEB?IFI!xIonBDEJ@@LAHI@EG@G!nIcoBBLG@I[H?!hIloBG@AC!hI{g
B@DGDE?!hHmgBNC?HUB!nGi^VAFEH@DBKDDBNCF@BDP@hCl@L`@KZIBQ@OFM?OAAIG?MIMAUHQ?IEMAGe@W[IEG@@GMIKAIEPK!rGwxALEEMNOF@PCHA@E
PEH@LEZo@B@LKRGCGHGCCTCb@g@NCV?NIP@ZFVBRFFNj@RHFLBR@FJ?TFPNTKZIABHLPOz@KJYFGHARIEMBLHBPKKKAIGM@PNDJNFGNK?UTCCKX?LIR@b@
Ln@ARNd@HBFD@\CPBZHJ?DJRAZO^K?AICCUAK@SHKBI?SFGFOBWLFIQFDIFEI?[NYGK@MGLAMGUi@AI@CG[EI?IEU]YQAQMPGCIIFIEBIMAQOCIE?@GC?E
SHMJK@WKBOICGE@KGEK@ICQI?ENCKDKFKBOAEDKCK?GACHIPL?DFARLDAP_@PWDODCDQEMSG[GYBOCCAE@[GEGHEJA@CFAHE!pEidBDE?LKF!jEmjA@FMX
CQJQ!dEqcBATCBGABM!~DadBBBQLKB?E!hEwlADNC@QIGSCAGe@@ERj@!`DuhADGAKFCDn@IGAI!`DykAH@D\AZG?CODK?M!dD}bBB?U`@ACDGFO!pCmaB
@BCFGFC?!fC{bA@e@GEFc@LGB]JWFTIT?f@Mv@BFGb@IB?PSM@WFW!zBesALHO@MGDC!fCm`B@DGFKHOBACDAVW!lB_~A@HBBHT?HKZEABQAIIC?AHA?KM
OK@AKBCJ?!dAonADDCLGBAS!|@qpANEIN?h@KC?Y!xAu~ADDSFORELCCLYNO!VyrA^EJUUOKU?QL_@BUXgARWJCJ_@HE@PLCJQTK?KF?BMBDFUD@@LEBEd
@WXOJIXJZNADNC^OPCRDB?XOGEMUDOHQd@?NS\HD@FGBG?INEU?ME@?\KFCPIFC[EIF_@![gmARNBLCRBp@LBPQGKGc@H?CHJFFPXSDBVQJ?DJEFOIFREB
GAKLSADLr@ABJEFQESB?FMDMGMAg@MMQDO@W?WMS!UmoAN@AHL@HG@DKFYDOCGEJA@K!tBcaA?TQNOX[Vi@XQN_@LMPOHKNURI@Dk@|@}@?ULONKHMNFFK
?GLAHG@MLIVB!c@uhAPU@VLDP?LPR@\FE@FTKFALEHFVIFA\Y@EHOHQ@QAMKDMCOOCG_@c@_@W_@OI?GHIFAJ]F@?LHCFLPJPM!gD_nAVAPDSFHFNEFDKV
MDIEGJFDAHJLEBOGMWHEEOIC?MO@HO!{Bwq@BPOF[B_@GHMb@SRB!iE`e@@PABEEG?AK?C!mEolAXRMJKGKA?KJBQO!yDaiAPXMIYYSINC!mFekADK?KF?
NTS?!sFmmAVEENPEDHM?ADKB@KG?OJ@Q!eG}jAPBYR@Q!qJyjADKEEDAF@LENBFJNBNC@KAGHYJ@BEH@INKFFBKLBPEHGACEEDF@KH[BFG_@AQE!kJ~g@B
B@ZI?AA?O@I!eJ`o@BDITEA?G@QBIDC!mKjl@BQCA?ODODC?KD@?IFIFFCH?NBHCB@DLFCDC?CL?TBFEJGADa@EGGHG?AJEC!uJ}cAHNENQ@GIEU?KFCFF
!}Jd`BBBCBKBECE?DMHG!{Kp`B?DED?G@E!gL~`B@??HA?!iLpaB?FEBAE!wLpbB@BCDAG!gMxp@FGASXc@BQD@?OFMB@BL?v@IMEF?JEFKB?JGVCXCFCG
ARHL?FDB@FAHQWG]@a@!{Mlo@@DKBEFKC?EPG!gMwjANHOHO@QKOODI!sOro@BTG@?W!sObo@LBABIAIH!iTcsADCJJEFBHJDEJI?KIBKIG!iUsTHLBAFR
AHGB?IEA?O!iUyMDI?_@B@AKD@@\C?CV!{VuHNDDAHBSt@IC@U!wXwDLKX@?HDFEFW?KB@I!eVcwANFHCLHFX@b@TZELO?Bb@HT?VNS^LHJGHQCEJMFESK
IISMMEg@BUc@SHM[g@WMWBKGCUZIN?RP!kY_ENFCFMDECGM!sZ}xABMGMTCDZRPM^TH?TSBMIAUk@KTU!c\xf@BO?QFH?FGVEDEG!u]re@Eb@IPAEDYFU
!i]dlA@HG`@GDEPE@CTIDE?Hs@NQFS!u^`b@PLGMDKDDDQEGFSLDCMVINHATOCCBPV?JIMCR?z@E@GKCFKO_@SKMEO?I!w`@|qAASTDNO?FW\I@E?!u^wx
A`@UE\ZJTQL?KNLJOBSAU@MC[AQJ[AIQGFCI`@KP@!u_@fCJb@AZUOSHWi@AQJSLHLC!wa@}FNJKTG@E]!ub@r~AFREHIBI]@KDI!sc@z@RTAi@NBPP@SX
S@M^QBWJ@DHHEHN?ZD`@CHHJAPDLCJS]CQC^GDEUIJMC@]KCKLCVEDGGEDHJS?IHSEOO!md@nfB@JGXCS@O!{e@pp@JFAFEDGI?G!ef@dr@HV?LEBGM?[
!{f@hjBBKAKFc@DNGV@PAB!ah@ft@HCCIPy@H?AOFMDPE\GJRn@IF@XIOa@I!qh@`HLBLULXPjAIpAGSIj@Cc@E?Ch@MKA_@L]K]DYI_@!}h@ln@?TIBIG
CQDOJ@!sh@jlBDMODBu@Pg@HR@^P@BF?PENEXIBAR@VEHGCBVHIFJoA?b@eB!ej@vz@DLEX@NGZM_@F_@!gk@ooB?TEBGY!ik@tnB@XM?ASD[B@!mj@pw@
R@O[LWLDLQMUQMUABy@HYHAJNHMH@Ld@@ZETHDXVLV@ZFNJ@BTNXTRNFV@@]`@QC[Fe@FSHMLm@Bu@N@RETMR]EOUI]HKLG_@MUMKM@QLMVUWQH]DEMFu@
CQPi@FE?c@P?VEBQJOK[USGK`A_ALFHYJQD_@DMNGBMDGVALZD`@PV@`@Cj@@p@LNFXl@r@COY_@Oi@A]HQJPd@KHYCa@USLAFKJVR~@NVALQ@Oc@Bt@DA
T|@LJL@HE?GE@BED@Fx@DNC]BEDZ?LC?DD@ELBNLE@EHHCBCF?VNMCGHQ@HBJCALDMP?@EXENLDRJL?HFHD@LTTRLBLC\OH?TGT?JD@DAHG@EFg@VMCIBO
NCFHRKLCJ@v@@FDCF?BC@BAFBF?LKL@PCL@JBPNPFRHHFDVADC^Jd@Bb@MLMJCHGBUHGKo@CKGKa@IIc@?[BEH?HJLB@CVFCD?B@?@Cb@DJHBOCC@SCQ@K
AGBKHSDEDBFALDV?@@VBLGVWB??IBEI]EEBULU@KMMAGWCIK?KCA@OOWGG?GDEJD@HFEJ?HHNG?GOEEFO?GWG@GGLE@MHMD??g@FI@OEKC?Ao@DNHE?OHO
NA?IJULKH??GNSBWCA?OBSFUNUFA?Gl@OBILANNDE@c@R?KORy@HIJBEWHe@?]N]TYDM?QFGb@I`@Ff@d@VLNL@DLDd@Aj@FFDXBXRR@HPJB?TF\FNDTNT
RPL@JA\FHLb@TV^RFJLJFJTCN@HIP@LKJH@PYLBFMH@XPH\Bf@ATJCNBHCDJBTGPDFRADMGIJEDPJNR@HD?PJNLDLSBSPFJVVJFPFFTEHK?XJXPB@FGVWl
@MFKEKHa@@SGOUE\OQa@EFWi@IELXDCJaAKKISDU@AG_AY]I]DOEW@YK{BO_@@]BIRG@Sd@c@r@OFEAYNcBt@UZGESHMEKOMIIBHFIJCCQ@CEYKG@KWE@A
GI@EEAIUOEFKCQBCCQBOLKBCCMP@HDBDJB@JIBF@HKBB@ADGBCTB@EJEBGAIRE@CDDABBEJC@MAABCCc@f@CA@EEBADD@AJEXGN?JKRUVKXHd@]rAMTG^G
FKTKHIBAEE@ECE?[Lo@n@GPC@KAOTMB?JURE@]PGAGN@DEJF@VCZ[FC?AJCTWREPKH??IPOB?FJKDYd@OAIBOVB@IPKJ?IGGI?MLEJg@V[JKJAHE@AJCDA
RCBK@SR[NC?WVOBIHOCQ?ODQGc@C[BYJCAF]PIEE_@H[v@Gb@QJKAIVOBMVI?M\QBOXQJAp@EVSh@Kt@@ZQ|@BTLCD`@Hf@IBSIEUEDJXJLLZHMNPLh@FD
H\HDFV?LPv@D`@C@Y}@AWGIWo@MAKKDVCDFJIJDDIFFR?JK@ECGJBXM\K@GLKGIOIEAO@MGO?OEMGBCHGMB`@DDELB\EZGFKXQgA?OH@?i@KNGVQ`@GZIK
?c@IWIEGSKy@@QK]D]FOCG@a@B@B_@ASH_BCYLyAH_@@SGQEW@]G]E_@FMCMIE@MP_@M[NACWEG@WF_@Fm@B[ASHYHZBc@Au@CQJSIUGRGKAg@BQJSAUHa
@C}@KBCQF_@P?OK?OSIKTGVUAMW@YHST[HP!ul@jfAFHEm@HYIWFQPOGISLAQ@SFU`@QReAF@@^FKDDGfAFz@DtAIJEX@POVGaBCf@@dAGHGm@?^E`@U]K
u@!{l@h`AJPM\AE?Y!ul@tn@D?Ah@BTKZGAAG@m@!wl@bu@LOOQIs@Ta@J@Ee@ESPgAHAEe@LSFo@FQPQHb@Jo@D]P]?]LDV`@GVS^@XJ@Xw@RKLDSjAZq
@FAGt@Kh@IVEESx@D?Bx@GPMMCmAEDIGSWGBGFI\Eh@CMMT?PGNDHBb@EfAGjAGNGS?ZSDQOGSEs@!cm@v}@BWCc@DEHRF_@PBF`@APELOp@E?@i@MT!wl
@wxA?\Cj@GQAYF[!ol@fy@NTATOJI?IICS?i@Be@P\!sk@hjAHr@GHKl@c@g@KRAcAB[?q@Li@RhALX!}m@e}AFTA^Gd@EE!{m@ny@FJAZCVIIC[DQ!gn@
uyANN?hAB^Mf@KICY?u@!}n@p|@FOJ?LH@^CTI??^M@?UE]?[!sn@rbAFGCQ?SHCHJBbAFp@?\EBIi@BxACZS[EQFw@Jc@?a@QZGQ@U!ek@}b@AjAGDEb@
I@CSK@Og@APQo@IDWoBAaAGa@Ag@FMDLPbCR|@d@|@PC!eo@dz@DU?g@FQDDHc@@w@C_@?iAFSFEBLDZCXBbBA^Er@UHGRAh@GTGG!oo@rgAL@FNJvACZO
a@Ki@!co@{aAHCCS?y@Hk@FOHBNhADNFu@CQLIEIC_@B_AHC@sAMA@iAJ_@JIFJNWF_@SSF_@Ea@Fe@EM@a@QNG[JsDJQNs@CoA@g@FON@DWC[Ac@Bc@Ae
@Pc@EWMNGID}@Ai@Hy@F[nA?HXAXHQNKDIFADDCb@NhAZz@FFMZNr@GHHPCZLDRVFABUZ@@RNFFGJ`@TFB\TDPZMFiAR[IKQG?E_@k@eAOc@]O@VPJTr@Y
NFr@^p@LODhAM?C\HXAz@D`AtAlC@_@JIBSIK@UT[PARNV@^FZ\LFx@`AJZ?JIJLZF@AFFFDDL?LTFTJ@JQVQJEV?HFBPFN@PI@OCSHCOOLCHBFC@CHKIA
@KEC@ERDZFNDRIIGBKOIJRf@JJ@RHHJKBOH?BOMUFQ?MJABZJHHPLHHSRG`@YN?BJJCDK^F@JfAn@`@v@@THJEFFJHZBRTF?HMDGEEZRb@PNLBn@a@JQNK
d@G`@@Xf@PNPVKFMEKNAN_@PGP?POC?PT@l@NN??MPGPCHIBKV[JGV@PCDGPED?@L_@h@I@KJQ@IFMAIBEFIBURJBK@]GO@MEKFUAIFq@HOFVb@EVYEQBW
NECCJOL]JKF?PFAJDCH@@CLF@Bd@N?HHLZVVX`@F?JZ@HNDh@EPF`@?@JNFDEDPJFDFQPo@P[Ne@H[P_ALW?SBJZALWXGGEDQTCNODMLD`BKpAYFAH@NHR
EVORERk@Z@HELFDAJHCB@^MBIFCFMN@TMM@IEAEDEJ?JBFCACD?CO@[m@o@@AJBNALGDKDYPOBEB?d@XAHDBH@N??HDJH@BB?JDFF?BH?JJb@NBPr@LP?N
FHDb@JJ@\KDKA[LAC]BEDG?EHQJODMLAFSLY?UJKRYJCDm@\?H[E`@LBDON]L@@TGr@[j@_@@BL?T[REBBRAVGJQh@QZe@h@i@F?DJFOPK?IGg@Kc@?QES
EG?GZ@jA\r@b@XTr@dAVTNFFLFD@DLBFDJBFFVHJADKPBN?^MBGHCbAAHCZLJJPh@j@r@L@NINC?CZBBCF@FHPf@DFFA@Ch@FHDJP`@V`@d@FLH^B@AJBH
CT@RHd@FJ?HEFADGH@?O@MFCEM?}@d@OLMF_ANc@@WPe@NQN[BQCm@M]UYAEDWHKEa@HKHCAUFy@p@SJi@MCBe@IKFCHIBABE?FRAFDFANKHMFMLBn@ZlA
EPC`@BVL`@AHGRg@n@IRIHUDSPEHMBKP?FIBCDSBGAOFEHCGWMK?ICQC]DIAIBGJQAEGIEE?MEMKAEKEI?MGEKSMGIAQSYOOYB[IKKQc@a@S?MHKASB[IS
CUGKESEaABIGS?SBG?MIUBMH?GOBAHHH?BEP@HLHC?KHCBGDWAGBOFYPIJm@HUMSODGEIOAKB[FEDa@DE?YLo@KWAQBMHEGCD_@IOYGc@SO@GCIDGG@JCP
JL@\INATFBBLKR?TSJILOIIJQUA]MG@e@KWEW?a@T}@CW@QIWIAKBGJAJW^GVINCMOOGHG[E?D`@DJ@RDNJ?DIASFBBTHXCJGCERKUCDC^G?@RXTD?BHAD
VBFJLDRGDQBB@VNVKDAVBVJM@H?JIHBBJCHKBFNSH?CPHE@JPG?LGN]JSPKBGJG@SCKJWx@MNACGHG?AJFDEDG?ACANDNN?HEHQNINU?ODEBDJ_@LSFBIJ
ANJHFOH@@HNH@FQCCCSLCFGDCJGHALGNW^SDIXXn@Ed@D\V@LPBXD@JJNFJGFJLBBLLL?l@NRAHGDIDCRDFCH@HOCK@AHEBMAGGSCUBM?GFM[DiA?o@KIg
@CURING\M@CYDa@WDHQOm@OEGa@EI]QG[?OCC?OBCIMGBK@IFS?KGAQIWH@DBDA@IFBADLLHCF?BUF@CUEIL_@UeABSDA?SICE[OBO?KIGQNO?O[E@DELK
@Gs@@i@IUIR@b@JbAKJERSCQFKGKQY{@G@IZD`@LRJC`@fAZLLMHSTPDT`@FPHAVNJ?VQDUN]NKJVf@BZIXUFm@DKQQu@Se@aAuAg@wAIk@@_@O]?e@Cc@
L}@DXJUESJa@Bu@VkAFOL?HTD^OxABLL_@\AJi@IAIJEMJo@EOMJSm@@QDQMKKNKIKLDw@JI@VJ?DMC_@KC[oB@OJR@WEMAe@G]JUKWKTGKFy@ZcBIMIRE
@AVGGOJE?Qc@QMCMBu@JCNRDMLEZBJULHZd@@UEGEUIEIQIJMGATIBSOOXMc@MBAIJIRF@UMHGa@?i@Hc@OPS@Ec@?yAKNKW?UIg@Cs@CEAu@BOIk@?e@I
CGSGo@Da@DZ yXu]LI@IBE@NVFBDH?LEBQHMB]E]CAMBUCENME?LQCDSGOKLIDBNN@QFGEGBEVQFEJE?@SM?CQ@OQCMB@RCNJh@JHBPRRPQL@!mo@ry@An
@CB?g@BM!qo@zcADd@EZGOA[B[!uo@mNHj@Eb@CMGJCi@FG!cp@pcABV?^C?CS!yo@zz@B\CNGHG?@c@FW!}o@p}@FGA^E^Al@ESCVG@H}A!}o@u`AFpBY
e@AOJaA!yp@mJL_AFp@NHBPNH?VKh@EQE\Qf@ONEw@DI?[EGA]!gq@{NDg@J\@x@Cx@CBAZGTE}@B[ES!iq@}^Bj@@@BVCTGK?l@CeADCG]B]!ip@m}@@h
@Cv@G`@MNCXMs@Ei@Jg@Pm@!yp@ju@FWDZLb@@b@Ah@ITEAEO?d@ETIJM[ASCFAm@JYFaA!}r@xi@B_BDe@B@PrB?k@PnAN`@Bf@BL@z@@[BLHODPD^FHD
ZBC?a@B?Jt@Er@Bx@CbAI@Cc@MHAMHs@MXC`@GOCc@EEGZKFBeAG_@?rBGb@GNEVEBG{AG]@WDUKOC}@?gAAy@!es@|ON}BFd@@vDBIAeAD}@Ee@FOHTEs
@G_BB{@FKLpABHB~@@m@Xf@V?JW@\D`@He@PC?TPY@j@FWDFBv@LYF?Gf@DHB[JYNEB`@Qf@JEJV@qA^jBFpAFRRZLj@HbALPL?JHN^NGb@R@ZQ\?f@IPS
LW`@MHQBQZMGGLWSE]GGOCJr@EVM@IGB{@Qr@@RENQUi@r@GXG?Kt@?nCQx@Es@Ag@CrAGl@GASuCGGEt@GOMeAA]IHGmB?}@DUIs@LuBIn@GAKcA?eAEY
AeA
";

/// The minutes from UTC, and the rings of the area.
const BANDS: &str = r"!-720 _]noB?uCbG??tC!-720 ak@xjByAtCkH??uC!-720 fw@foB?FoF?FuCfF?!-720 p@hnB?d@eP??uCdP?!-720 zm@xjBbA?GtC{O?wBuC
!-660 _]xjB?kHfJ??vJn@??`@o@??f@cB??uC!-660 `o@laBdG??jHgF?BeDKaBSC!-660 kHxjB?kHhE??|@bA?`@i@l@??vG!-660 mk@taBL`BTXD
p@Rn@q@dAeK??kHtJ?!-660 ~C~gBbB??SrD??oAz@??mBl_@?@^RBJ`BCdDsf@?S]{A?gA_@?[!-600 c`@xhBF@g@eESoAgAyDMiApl@??mBrDoAbB??
jCf@??p@z[?BpAHFLzAH@CrBm_@??lB{@??nAsD??RoC??mFrB]?{A_@?iHlB?f@iE??jHgE??tCcB??g@n@??a@o@??wJgJ??`MeF?cAwBx@?vB}A
!-600 ed@ooBdF?cBfEaAaB!-600 ym@`xA|AAInDQdBDVuJ??kH!-600 ~m@`xAfH??jHeG?BkBQg@E}@IG!-570 bGrtA?lBkC??mB!-540 dm@xnALZ
M`ALTCf@NjC{[??q@g@??kCS??mBl\?DL!-540 tl@tnApI??jHgH?OkCBg@MULaAGEAUMH!-540 ym@tnArA?AXH?HjCLNMl@@h@zD??e@Z_@Qg@Zi@b@
_@Ha@NAJJDt@L@d@q@EE]RKGNGZk@PIHJNWzk@??lBsDnAkC??lBeh@?LhAfAxDz@tG[AwB|Ay@?s@cBq@?So@Eq@We@UsBPgBHoDkK@?kH!-480 gp@he
ANfADIBnATjADHJq@LBFlALM`@d@Jq@FILD?ZHJQ\aK??kH!-480 tl@~mAHq@?cBHKGsAF_@|H??jHqI?!-480 uj@~vAJuAl@E?o@RC?YVDRq@^OLk@L
CCm@RK?oAt@?B`ADHZQr@yAFCDFZg@^F@S^EL[XFA^KDHAXL?Rb@??WH??{@rB?BL`@Kf@PtAw@K|AxA?@wAxF??mBz@??lBrr@?@BIXFtAIJ?bBIfAm\?
?lBoA??mB{k@?OVIKQH[j@OFJF\SDDe@p@MAEu@KKO@I`@c@^[h@Pf@[^?d@!-420 gq@d|@B~@PBALvB?VmDn@q@Dc@r@??bGhC??~C~B?HUFThA??wBR
?HGBq@PIDPBUHAJFFEJNh@G?J`@A?NFA?Kd@@?HL??RbB@?b@h@CP[TLXGDRIZZTx@i@?MTGLFEHLTTOR]p@yBlX??lGnA??mGtY?@`BBJHEH~@Fm@J?B[
LOBxBCh@ICEL?n@sr@??mB{@??lByF?AvAyA?J}AuAv@g@Qa@JCMsB??z@I??Vc@??SYMI@JE@_@YGMZ_@DAR_@G[f@EGGBs@xA[PEICaAu@??nASJBl@M
BMj@_@NSp@WE?XSB?n@m@DKQGgCKGTo@IK?[MEGHKp@a@e@MLGmAMCMn@YqACqAEHMgAaF??kH|D?!-420 xk@|{@lJ??jH}H??o@DMHBBi@CwBMLCZK?G
l@I_AIDCK!-360 is@pr@L?Dp@fI?HT`Ax@nBALTj@??SJIJH?RN?HNLOX?DRL?H]ZFFm@JEFS\Nd@@DMNRl@DAMPOLa@R@PPt@Mx@DIURUT@TKbA?F^TT
Fu@|BElBD@FVBFA?Izq@?GrAKX?xAObBuY??lGoA??mGmX?eAvC]LESDIMGUF?Lu@h@_@UH[ESYFUMQZi@B?c@cBA?SM??Ie@A?JG@?Oa@@?Ki@FKOGDQG
GVIQSN?l@[D?vBiA?GUIT_C??_DiC??cGs@?Eb@o@p@WlDwB?@MQCEgA}D??kH!-360 vk@p{@Li@BgCJYFsAhI??jHmJ?!-300 at@di@`@?BeBLy@d@n
DLRPhALTFc@FT\uBjB?T[JRHu@^iATT@RLFCXJBRUBLLEBLJILFBGLLRK@J@[LPFOXJFO@FHINFAf@KTHCENFEDJROHF?SN@He@UECKBCBLHE?a@PK|@KR
H@P_@LJl@Av@LRBYZ?PQVJrM??tAtC?LQP^d@P@Kh@O?e@PQAc@`@HTKHH@@FMVEQHFH?f@J?FO@Rb@M|@JCJRl@ZBRP\SFB@QHAKa@^@?S\Q|@LLKb@TF
Lx@E`AH?tE|F??wCLCDHRMnCp@pACDIJDr@g@d@yBfE?\j@Fe@NDDG@ZKZBd@R^Cd@JHBWHf@FWXCL\IfANVAF{q@??HG@WCAGmBE}BDGt@UUG_@cA?UJU
ASTHTy@Eu@LQQSAM`@QN@Lm@EOSELe@A]OGRKDGl@[GI\M?ESY?MNIOO??SKIKH?Rk@?MUoB@aAy@IUgI?Eq@kC??kH!-300 fj@dj@A[EDCIjL??jHiI?
Mc@Hy@Mg@YBGVIg@CVKIBe@S_@Ce@!-270 qFni@HqBFKVFDYPAHQNPJEDNLBROFFH`@FBMd@b@OBK^h@IZWDGLKKUJa@I@b@QP?d@i@NAJe@QW]AQL]?K
!-240 e\|a@I]H?DYOKbY?Oj@?l@VDBJN@h@]Jp@^AROPc@xAj@f@QLOFaCdBNZ^XHTEJc@NAf@ZX^~@NR^Ej@a@SGB[~@c@b@?VPDMDG^LN\DNXj@EZZb
@@RLz@MTNNCLNb@GRPp@?HHJIVB@ODRHODHTANLXBLRVGAQRBFIDeAr@BDs@Eq@E?Cl@Qb@q@TSYQCUc@Q?ETOLKKEY[GQa@QD@VQ@@m@IM]EQsAa@Se@V
Hu@c@m@fZAg@pDM]CFKCCOOLEKMRSKC\GOSh@KC?f@UCSoAGAAVICBa@AIKD?m@GOIHKg@Gd@LbBIFB]W_AEVJr@Hd@DDJQNl@FEHDAXN^gE?e@xBs@f@K
EEHqABoCq@SLEIMB?vC}F??uEaAIy@DGMc@UMJ}@M]P?R_@AJ`@I@APGC]RSQ[CSm@BK}@Kc@LASGNK??g@GIPEJ_@OUSSAJc@NLe@GCIa@GGSNMCEOKDO
QID?JQ@EXWGGJMjBJD?JS~@uC??uAsM?WKQP[?CXMS@w@Km@^MAQSI}@JQJ?`@IDCMCBBJTDId@OA?RIGSNEKGDDOIBJU@g@OGIHAGGNYKGNMQAZAKSJMM
CFMGKHCMMDCMSTKCBYMGASUU_@hAIt@KSUZkB?]tBGUGb@EEc@eBFo@BCBHbA{@By@Ru@DDHENa@HJDKNBJg@HTN?Li@d@Rv@g@fI?e@X@\KLGOYC[HKRJ
Rh@GbAr@HI?w@FLFCDM!-240 gw@x_@rC@DfCMz@CdBgC?!-240 pe@fc@FOT~@C\HIMaBHe@Hb@M??RX??SG?DCHR?h@FGBFCb@HB@WF@RnATB?g@JBRi
@FNB]RJLSDJNMBNJBBGL\f@qDbG??jHkL??Yi@??XG?O_@@YIEGDOm@KPEE!-210 s^pa@DLJMC[JMFDBMVIRJC\I?H\MHC~@SAu@o@i@FKOLYXG
!-180 at@lVV?BaGPaBDTNwEd@lC?nBfABBaBBJFi@Vz@JBH\NJGr@d@BH}@^zAJjB`@v@N~@rj@?Lm@p@K`@Hz@n@zW??tCv@??uCpM?AjBIt@?tAKr@g
Z@b@l@It@d@W`@RPrA\DHLAl@PAAWPEP`@ZFDXJJNMDUP?Tb@PBRXp@UPc@Bm@D?Dp@Er@s@CEdAGHSC@PWFMSYCOMU@EIINESANiA@c@KEKc@FMOOBUOy
@NUOc@A[[o@BKUWCSSF_@LEQE?Wb@c@Z_AFC`@R?{@QQ{@MY_@g@[O@Kb@UDYI[_@eBOEzBOTg@PyAk@]n@g@DKq@m@^g@U?m@Nk@yc@?w@f@e@SMh@O?I
UKf@OCEJIKO`@IDEEM\IpAcAz@GGGp@i@wDEiCsCA?kH!-180 c\bb@DBMLEO!-180 zo@rVWsAv@??lAjE??jHcG?Js@!-120 gw@`MjC?MjB?~D}B?
!-120 oj@`Mx@?@RT\DODFDGD_@DJFMrM??vDhA??wDhJ??bBbB??cBnv@?PpCd@xCqM??tCw@??uC{W?{@o@[Iw@JMl@sj@?O_Aa@w@KkB!-120 rn@`M
rG??jHkE??mAw@?SoBV??{@_@??ICg@!-60 at@tChJ??rEFDDp@K^y@?ISI|@e@CFs@OKI]KCSy@Kf@EQWGEHGUKVM_@Gd@g@cDOvEEUGv@kC??kH
!-60 dk@bEX??m@fJ??jHcH?Aw@S]C[MHIUAPGA?YDEBDEk@CIGJCSKD!-60 wf@fLFQ?_GL?FJBKhA?F\FWb@EHZJ@BZP@HMNRPQGg@vC?N^^GjD|DtBA
?_BNP\HPRf@TV@FOPDXIl@HRPVOV@JKP?AOXa@l@O`AoBdE??lDfAA?kDlO??lCvB??mC`Q?FVE^Hn@BDFGBRFKBHDj@CEEDAVFBBQHTLIBZR\Bb@ARov@
??bBcB??cBiJ??vDiA??wDsM?!0 iYbDHg@JLX@?JLKf@F^w@E_@FOn@KFKFBFr@LCl@bBZ@zBcEPOFYNAAQbAFLfATCJQDDDUNEV^`@Ol@?JE?q@d@[?a
@`B??~A`A??_B`^??bB\??cBfH?FjBID?TDFJUF`@?^GGMV@TPH?NECKNFb@aQ??lCwB??mCmO??jDgA@?mDeE?aAnBm@NY`@@NQ?KJWAWNSQm@IYHQEGN
WAg@UQS]IOQ?~AuB@qD{D!0 tj@eFA[h@??jBhJ??jHcK?Gc@JODB?OQIAULWFF?_@Ga@KTGK@SHC!0 uj@uC|B?Xv@XHp@ULk@jA?Jv@TJd@`AVzBXGF]
`@g@Z@NHGrBwC?Fd@KPI@KSILQAC[KAI[c@DGVG]iA?CJGKM??bGGLAb@GBCKE^EFEGENWg@Ji@Eq@GE?sEoM??kH!0 wp@dM@iB?NFe@N^HWFTDIXHCdB
!60 gw@uC?kHpD??uFpB??tFvA?EuBTaAVt@MACr@X^Ap@KNDRR}@HDLKHDLIx@|Ap@FZ[P@f@\VGDiAVQH?FLBG^INXLAFNLO^b@BPRYD@B[NHJMPLRKH
d@VNCNNSNDHEDSNAFQ|@?Hj@LHPCHNU~@SJOhAR@LVR@JPj@KZ?DH`@SBUNIPk@Oc@lA_DjA?BTt@TBK`@IRMV@Na@F?NWJ?DMHCBAEd@Px@JC@MFPVS@R
JD`@UBF@IXQ?b@@FJA?X^DBLZCHHNEFc@jAGCc@f@??f@dAATYAYDKL`@IDDl@hA??R~B?Hb@CNMDNLz@a@LADH^KHa@Mq@nU?ATJR?NIECJDf@OJ@ZHDA
tCgH??bB]??cBa^??~AaA??_BaB??`@e@Z?p@KDm@?a@NW_@ODETEEKPUBMgAcAG@PO@GXQN{BbE[Am@cBMBGs@GCGJo@JGND^_@v@g@GMJ?KYAKMGFB^G
?DRYDOc@FuBe@GOHW^G\YFW{Be@aAUKKw@kA?Mj@q@TYIYw@!60 vj@uI?o@BGHD?IKY@UjK??jHiJ??kBi@?Di@ICAWBO!120 jj@mU@_@xK??jHkK?Dq
@K_@JSKsAGKMFEW?]!120 kB}NDc@NUEWTYTBDKXZb@FFAEODEPAHFFG^\\Cj@[Tq@AMh@Q@q@[}@vAGd@TVn@h_@?A^QV?^FVREJzAKRJ^Ep@oU?Lp@I`
@_@JEIM@{@`@OMLEBOIc@_C??SiA?Em@HEMa@Cd@UXeA@?g@g@?Bb@kAFGb@ODII[BCM_@E?YK@AG?c@YPAHCGa@TKEASWRGQERMGBI!120 w_@wSBOFGJ
B?QNI?c@HKDi@JF@GDHDGHBB\RNFELHAJL@l@{ATEAYLONA@K@C@CBABNl@OEf@PZh@FRj@VILl@RSXd@@XVD?Md@[FBHO|@E?xFf@??RH?mA~CNb@Qj@O
HEV_@PEI[?k@JKQSAMWSANiARKT_AIOQBMIIk@}@?GPO@ERIDOEORBOWOIe@SJQMKLOICZEASXCQ_@c@MNGOM@OYUHEk@L}AQG!120 yj@mPJ[RPN_@NPV
S@FL@LSHJN_@t@pABVJe@JNPGDHZQH^FCFRL?DZI^MBEd@NXYHg@]QA[Zq@Gy@}AMHIEMJIES|@ESJO@q@GQMC!120 {r@mVf@?Ad@h@??e@fE?KhAa@jB
DtBwA??uFqB??tFqD??kH!180 iVyY@e@VIBSb@PRMJYJGN@VS?Yb@UN[r@?@PF?VSBs@LGf@JRz@p@WDLr@??cAz@??bApJ??vCp@@HMA_AIMNO?m@dT?
?fAf@??gAvJ?Fn@HFC`@PAEd@^dCPNAVi_@?Ma@]]cBAEBZ|@Ap@i@P@LUp@k@Z]B_@]GFIGQ@EDDNG@c@GY[EJUCUXDVEJaAr@O`@WASLa@HCJu@UCUuA
??Sg@??yF}@DINGCe@Z?LWEAYYe@SRMm@WHSk@i@G!180 oa@qK@o@LECbA!180 ph@y_@tM??jHyK??_@OE_@eCDg@KDEGB]IGGo@!180 u`@_NEc@M?G
SGBI]Jw@N@\e@@XTG?PPDM~AFj@K?CFGMWF!180 {r@gY?xAkC??kHjC?!210 sWc[H]O]DEHDHMMy@b@i@SeANi@PS?QTAZNJGFD^CHSTRZUDQ^GFZXFM
pAYJJd@JFM@Yx@i@Z?XWROAKFKXSLc@QCRe@TGEUHGK!240 mOu`@JMKCKe@VGFSHiAIyA`@W~w@?G|C[rA?x@ea@??l@ONHL@~@ILq@A?wCqJ??cA{@??
bAs@?EMq@VS{@g@KMFCr@WRG?AQs@?!240 yr@ei@P??s@hC@pAbB`@?FHDWJF@ODD@Et@~B|@FBr@J`@?|@LGB[JHDMh@IFJDKFNBKJTBIPBEVV?RN\v@
JEE^d@NLQ?OPOBHJ]PNN@BI?JN?b@e@n@MLz@IJIEEDN\ARSRANO@MN@XUDm@zAMA@Ki@SC]ICEFEIAFKGEh@IJ?b@OH?PKCKJDf@QJG][d@OAGr@OLg@B
KOKd@CWu@qAO^IKMRMAAGWROQIXKAAFYeAVoBgE??d@i@?@e@g@??kHkC??kH!240 ~h@gd@Bo@h@??mBxK??jHcN??y@!270 _Wkk@HKVAO_@DGCK?GBC
L`AHFNGLJFA@VLGDNTBLr@ZHFh@I`AUSIR_@BGEKF]OF[o@}@Lk@CY!300 cVum@FUNGAEDG@I?GRf@Ad@JGNDRYFLLA|@v@?^PNt@_@@n@NLNSL@\c@Oa
@`BMvCaAPUSS?Wh@?TMGWQI_@J_@\}@Ke@DYk@ls@?JfAR\Lp@Uj@@^UV?n@_x@?a@VF|AYCGYICCJQAEP[THaAGi@[IMs@UCEOMFAWG@MKOFIG yCml@?
Y_B??p@zA? v@ik@fB??i@aB?!300 fi@gi@?m@TWA_@Tk@Mg@Bi@W?KeAbM??jHyK??lBi@?!300 gr@yj@?r@_D??kH~CA!300 i_@w_@DWPQIAHUKOA
c@LWEe@ICDMTKLJXe@LZI\^j@N?b@y@Cy@LWR@?INC?WJKOIOm@LTFSGIL[Pr@CRJB?uAPC@STGAd@N^W@KJZ`@BXMj@HRNDVj@ITS??PQROh@RdAc@h@o
@Lc@d@O??KCHOAQOK\CIQN?NMPg@SJQCIKDIOKY!300 j\y_@?fAg@??gA!330 cUuo@TUNBNMBTVETm@ZRXw@?YPa@Bk@]ACIXI?w@ICIHAQ[i@DOIKLK
FFFWFHHCCRLRt@RCNh@Fa@JNLMHY[Gt@Q@BFKPNDHQLRDMLBj@O@h@\LHTz@|@Tf@d@E|@J^]^KLDJVCJQDi@??VRRQTwC`AaBLN`@]b@MAOROMAo@u@^Q
O?_@}@w@M@GMSXOEKF@e@!330 gEgm@l@?Cp@{A??q@!330 }B_z@l@n@sE?Ra@CQ!345 _Rcr@p@sA?k@\BCj@Q`@BN]`AUK!360 jh@}{@zM??jHcM?I
m@KCFk@CiDKM!360 qOiv@DWPAFu@XZLIOMn@EAFN?p@g@j@@FYUa@NGlE??XKRFFVKf@i@BLORDDl@g@jF??X\??Yj`@?ETJLBhDGj@JBHl@ms@?s@s@U
c@UEAi@k@NMCELMSIP aCox@p@??Gs@k@_C?O?BPS`@!360 uPiw@F]RI?~@!360 yq@ap@N??oEr@AjArD@\`@@Fe@HVD[LEHd@JSAe@LWNXV_@PCDSJB
@_@LAHRBMHBLTL_@RjAGdBXH\n@?z@GDTHJYDPVFJQJ@?q@LDUeAHFL[p@i@IMJOEe@Zc@C]LKL^XBAp@`@LFCBr@BK^EHLJARh@?VLJC\RR?xAKCBSQs@
MZFHGROOPf@NHKJ?VOB?HSAMVBx@c@x@O?_@k@H]M[Yd@MKUJEF?DHBDd@MV@b@JNITH@STCt@[]W?DYQACHIUEJGOEJGKi@HELKIKd@IUBi@Ka@Cs@}@G
u@_CADEEANKGEVGIa@?qAcBiCA?yF_D@?kHhD?!360 ~Csl@?h@gB?Di@!390 `F}{@\??X]?!390 yP_|@PURAL@VVN?C[P?DKLFBOJECSXTHh@VD?Dj@
]XLVQh@Il@\AJqB?YFT`@CTs@BELS@ST]ICIc@ABOu@SMSBSIB!420 _e@os@FOH@?o@J]DCNND[XPLQJRHGFF@OPFJGXX@UPQBJFESw@R}@R?@ZLPVUDN
^FCj@[AULQl@KB?NKBB^[b@Dd@KNHLq@h@MZIGTdAME?p@KAKPWGEQKXUIFE?{@]o@YIFeBIQ!420 gw@ieAhD??jHiD?!420 qM{`AH[N@FKB]JEGGRCT
XLAFQIWWKMHMCE_@lH??nELRK?INFPBMP@p@U^o@O]}@B?eBdA@JOMe@Ba@NFAWP?CETIb@Xl@N?s@l@?@ZFF^C?j@`b@?Dd@LVQvBGGGNBJHI@\GCCPDN
NBAj@uh@?m@f@EENSCMg@h@WJGGJS?YqA?@Mm@[i@HWPYMk@\?GS?Mm@YUFKY@?m@!420 ~g@s_AToBCUN??o@dM??jH{M?@k@OCEOBQFBA]IHCGFS
!480 `h@ieA@]Le@FCAoBMsAL_@nM??jHeM??n@S?!480 gw@unAfE?f@jC?vBz@?J|@HCHZDMDDFIDQL?BMJr@NPF|@HO^@DXBMTCBKPXJs@?^J?DJHMJ
FVd@JSF?@LJIHNMV@NH?JZLFMLDh@NJJKJTXBBPVcANHRgAPG@qARc@Bk@WgANgAK[EB_@_@I?ELIQEu@Nq@z@[P_AVEKiAJAr@`@CVHRd@CFJIJJBF`@J
AEZ^l@N??MZLFa@ZD@ITJ@LN@GQZIQWlC?HR?~@T?NPNE@_BpK?zA~@jCSPZFGMIPGXm@v@?P]jI?H\zT?M^LrA@nBGBMd@A\ab@??k@_@BGGA[m@??r@m
@Oc@YUHBDQ?@VOGC`@Ld@KNeAA?dB|@CN\_@n@q@TQACLGQHOJ?MS?oEmH?D^LBLIVJHVGPM@UYSBFHKB@JM\Q?IZPXE^JPTCAHK@FPKDALOEEJQ?BZYEM
Qa@?QR@\GGMHHLEN\l@In@RRODBr@o@lADRYn@WDCUw@\Eb@ODI\EOUFARKBYWB]MK?WSi@K@IM_@DCJCs@GBa@M@q@YCAQKEAQJCPm@TMZ@Bk@_@GEOWT
MQA[GCKBAPKDEd@Rv@GBCIQPATYYKFQGANGGIFKSMPYQEZOOEBK\Ar@GEIHKa@M^MUICCLMSIBA\KCERSDGTEEGLOYMV@d@KRIe@MDEZIWGd@a@AA]kAsD
s@@?nEO?CgTiD?!525 dSynAIBI]J?!540 cg@ybADEDLBYJCDDBMFFJCBM^VFEGu@JC_@_AH_@H@@_@VECZJJHMFBBj@XIFSFBRx@JIHLB\NZ?h@LHDKH
RIn@@t@QFSfAOIUbAEQYCKUKJOKEi@LMIA[k@Je@GIKJAMG?EPOCM_@KGILEKK?!540 fh@yrAHoBV??w@|L??jHoM?@[Qa@!540 gw@unA?kHfE??jH
!540 s[ewAB[NIL_@GQLDJMFb@RNENrN??`CdG??aCjA?p@\lC?@UP?h@LfABVHBJCFSCB^e@r@GG@UO@?LUO_@DT^G@FLIXKDBr@PHBSLNd@PQ^w@?Yl@
QFLHGFQ[kCR{A_AqK?A~AKDQEAKU??_AISmC?PV[HFPOAAMUKAH[EG`@[M?LO?_@m@D[K@Ga@KCLUIU@a@M]cBeBm@GQMHIl@FLE!540 zRcqALm@j@Y\_
@Ik@l@]Jk@rP?QtD@v@P`@AZoT?!570 vEarAJEHYGMFASa@\CTN?MNAATFF`@m@`E??{@jB??KJ??JzB?OXO@QNHj@]^k@XOp@Bj@wI?s@c@CRQG
!600 kZmaBzR??dAnF??eAfA??q@VA@d@l@|@PHpAy@nb@?QfAHNGnBMV@`@IICDAl@sP??VIDyB??KK??JkB??z@_E?DQGSRB@Mm@Ss@?i@MQ?ATmC?q@
]kA??`CeG??aCsN?DOSQ]wAqBqD!600 vh@axA@m@BEHHAa@LWFoBIOPgAbL??jH}L??v@W?!600 }n@maBbAvBDfKp@ANa@JXJODBNn@FHL?J_@DDNQDU
OK@SISDc@Mk@DELPPYRTPMRf@Z?HfBVRCJHIHPHMDLLBDg@\p@@SJ?@IIu@DGPFEXH?Hd@RNJQL?FHK`A_A^Op@Dt@HPDMH?^^DCJZOfAVfACj@MNISEJM
I?i@O[C]IMKHSy@GCGRYHCk@GCILIG?_@UFA\IAI^^~@KBFt@GD_@WCLKBGGCLEEIBEXEMGDEv@QYCJUBCLEY_@AING}@OQKs@CLM?EPGHEEELI[IBK}@{
@??wBg@kC?kHgE??kH!630 ~RubB?RS??S!660 k_@yjBhR??lF~F??cApE??iDrQ?hFrCrE@?uClM?QpBHVJ@Qb@c@FEs@ECEFOw@De@CCEH[[MRSvDMV
Gr@ob@?qAx@QIm@}@Ae@W@?p@gA??dAoF??eAwV??aD{@wA nPkgBf@??q@g@? jRabBR??SS?!660 xj@ycBFqBLgAJQZZDIDFG^Jp@M??rAbC?AsEjE?
?jHcL?Fs@!660 ym@yjB|AAFbFALMAAq@KlBD~AMj@KHE~@JhAPJP`@Pc@BVFEFPHEDn@Ra@DPBIBDJf@Eb@HRARNJETOPEEO`@QKOo@ECKNKYO`@q@@Eg
KcAwBiG??kH!660 {g@ewAD_ARg@DLV@HN@YJOLFBPL_@jB@dCkCbAjBTt@KLMEFPM^OHCZm@OMDm@GIHPLl@F|A~ARb@A`@HZGDMQ[FISBWs@a@MFLd@?
\GDO@IQ_@LMKKg@G@DYQGEFHt@AHK?AR]q@Ef@MCEMILIQIHBKWSIgB[?Sg@QLKSQBGRKM!690 vQ}hB?p@g@??q@!720 ak@xjBp@eAp@?vBzEuH?
!720 gw@ooB`R?|D~G?`Dl@dAeCjCkBAM^CQMGKNAXIOWAEMSf@IrACEGNEQS`@Eo@IDGQGDAWGLCCCZg@o@KiAD_AJILk@E_BJmB@p@L@@MGcFkK@
!720 nKrmBvBz@?uCzJ?vBtCi]??e@fB?~AiAp@??r@ b[|mB?q@g@??p@!720 tm@wfBJv@BIZ?LQBUEFEEIYNaAFcEpF??tCkE?@rEcC??sAL?BF
!720 ~s@ooBiC?EtCmM??tCsEAiFsCsQ??hDqE??bA_G??mFiR?jAuC!765 b[jlB?p@g@??q@!780 p@`bB`A??xEfA^zA?R\zE??tCwB{@cB??s@q@?_
BhAgB?!840 rBnaB?PoB?a@h@cA??eB~GkBh@A?zAsB\
";

/// The country on the one side and the one on the other, if there is one, and the line between them.
const BORDERS: &str = r"!AD,ES shGuILd@?LKFAGEFMC!AD,FR shGuIIAAIEJCAATEL@LFF!AE {aDo}I~JfKMnHp@dC{@fA!AE e_Dw~IDKLE\@LCp@BNC!AE _vCgnIDYCKEAF
GAMCAE@EPI@Pd@DB!AE,OM {aDo}IAOJCX@JDHEFDJAHKAM!AE,OM c{Ck_J@HLBJLBLPLCLSLGCDISBAD?NNR`@@NENJXAFG^H@a@ZMLd@CH?TLd@D?JM
RAPJXDNLd@J^PVFz@?!AE,OM i}Cs~IFQB@HVG@CEE@CE!AE,OM y|Cs~IACAAABD@!AE,SA {lC}wINN_A|NcF`Ec@B!AF,CN kfF{pMKJIRG@AQIG?WM
SPMCS!AF,IR s}E}}JLC^PP@@LDBJA@@PI`@NV?PTN@Vp@f@e@@p@BALRNJz@GXFLCN]?e@HMDPJ?HLj@d@P@`Du@^BJFBCdA?`@EVmDHIN?l@QHDT?dE~
D!AF,PK kfF{pMJ?GN@LP\?TLF@HMt@@rBH~@?n@Lb@Dn@DJHCBTHBN`@BRNA?FKXPJFADN`@r@RHRe@D?JMZQPDJSJ@NGNPD?TUHFLPJ?JFLb@XPNVT@?
NDDPENYRBPAJHJ?HVAJHBBbACd@O`ABXPBb@UD_@JADGVBX[J?V`@@LJJFTCTDR?VHJFBXAPRFELCPLFNLH^G`@Bd@It@r@Ln@SPMDI\FTDYBHGn@GHALX
PHNBXRZAXB@RIB_@J@VpAE|@?BM??NTn@VFRTJb@~@RF@VKf@@b@PRWVZz@fFEj@?bAP|@PNGVMnAPxEyAfI!AF,TJ ugFasMSRKX@ZAZGJDB?NJDV~ACD
@JEBO[QAIr@DTANN`@JJ@LPh@d@XDd@AJF\t@rA@d@ORQBQLWD]CQGS?OCO@]GG@KKOAGJHf@GNq@SM?]n@ALKN?DF?C^FVBCFNLBBDZN\j@DAAPJ?HEBI
VEND?DNJA\MPFVCHBn@FBRTd@EDERVBLMX]XCRJEINBDJAE\D?FFBNDD@VBCBD@RP@APP`@YZITOA!AF,TM ohFw~KFJEHBVGLCNIJMj@KJAFHBBNNFN?P
ND~APp@HHd@Av@b@VCNB\TJb@JDATHRDBNAE^HVBd@P\@`ADBJELSNXRCNBH^`@z@ANITZZ]J]j@APFb@CZWh@OF@N!AF,UZ mgFsfLGDCVDLKJJTDXMLC
LKBGPF~@C`@!AG qiBvaKGAABCIIA@GHEEC@EDB?IBA?BBCDB?FF@EF@LGD!AI eqBxhKAGHDHRA@BJEGCGII?E!AL awF_|BgAZ_@jAi@d@Lc@{@`@s@O
A[eCNCa@i@BEj@!AL,GR i~FabCNDTSRBPN?RHLJ?NLd@HBL@\LH?NLCROFDCPF?DCLHAFDDGPAP!AL,ME qdGaxBUBECGBMCKPE@[YGC_@a@MEIK?GHEN
BHMGc@IK@C!AL,MK udGq_C@DLAJHZEFPJAPQFBBFRCPMJA@M`@MBIEM@SJE!AL,RS udGq_CQEq@RU`@?Pa@PKP!AM,AZ aaGgxGJGD@@SHMDD?RH?@GE
ALS@QCUJ?NWBKNFHVHLLCFIXQb@aAAKHKNBXPCl@FJB?D_@ROL_@NMFOJIE_@FK?SDCNDBNFHDAJYFCJOFPEP@BF?HODAX@LE!AM,AZ {qFk_Hy@b@I?IE
Wl@OGS@CNNv@GVMHBTQ?SVHRB^!AM,AZ w_GcxG@GH?CHGA!AM,AZ w|Fm{GCGEA?NF?@E!AM,AZ a_GmyG?CAACFDA!AM,GE aaGgxGDFAZ@BHIAn@FJE
DDLETBJGRHJBr@HTAb@@X!AM,IR _rFuaHGXJn@!AM,TR }_GonGPCDUJMNCPKNALBNJABBAFNJMLFNQDA@BJIDLDCPo@@WEM@m@Re@ROFQPO!AO j^ajA
?MDCIA@ELFENXSx@UH?RNZK!AO rc@kqAp@rD~L{EpA?`AjA|HyC|ECnC`AvDzDzIhAhCpAtGE!AO,CD ~[upAB?Nt@PDHLFBBLJBBFFTD?FODApBBA`@F
X!AO,CD |bAytC\R@FMhABPP`@Dd@?NINHVKl@TJDRLRa@?QF[DIIGSi@@MFUGo@Tg@FIL?DMJKB@BSNq@Pc@KkAAu@O?BWC{@N_@Te@Ck@OWASBQJ@zF]
?k@Q?x@ND?xCHCRH`@@^ERLANXCf@HRE?tBMD?j@L@BZCb@BLFDHA?VMTFNANDTCJK?STGCYXWDGLWLGEANM@IPSH[B@EKAGFUBEN[LWDICIB?BIACDIAA
C]AIDIPCCCDQBGCGR@RGNDbIBVAbAER@VENDz@Ar@DFE^!AO,CG ~[upA[\QHCT`@ZHl@LBRHBNGH\JTV!AO,NA xjBqhA@IOWG]@OLMCc@D]Yq@MMIWE_
@FSEQHWNID@j@gANSAk@CA?oYLGb@]TWHYBYCm@Ja@Cq@HSEC?_@FOCi@EG?KFSRY?a@FMCOCCKq@?MN_@iAmK!AO,ZM |bAytCTEX@BEZ@ZIHHJ?VJb@G
JBt@BHANKTA`@Rl@Jh@Y?rKxR?NM?FTIBINDZMLQ?QNQ^Q\g@TKNUFWZSHOJA@YHKF?!AQ z_OhbI]aa@j@aAv@rCViFy@sG\YqEcN_BoPl@wHmAsKO\Wi
^e@`EmA}u@aAzq@}@aF?fEa@wBOz@TzWy@tKk@d@}CaF@aD_@t@k@yA_A_N_DcRuBa\{@gd@i@zB}AuE[`@u@oAAyM[RgA{DDnLSiCStCk@GmAaEDiIoA|
AXiEsAmKq@AmAiB[bGw@f@OiCz@sDs@Ug@cCYzAOkAz@kEf@NJkAl@EM_F[b@cAk@}@dANaGo@yB^wAhBrBOyLl@yAm@g@f@kFm@aEVaAn@Z\uAsAuCyAi
MkAe_@aAd@x@_ESkCe@n@UmAhAiC`AuJqA}A[oC_@vBCiBz@oDDkKq@uC~@LP{HiAiDf@gAhAhAh@_C[eIm@AeAkB|@eDVtCRcBJ_EsA{A@gAX}@f@Rh@a
CFmMWVoBwO{@eQeBq@wB`Bm@mCBwEfAjCh@qH~AUUeHr@aAi@uCfBeFi@ZSmA_@DW{B{COyAwOw@y@WiKWb@YeAB}G_@k@[lAa@q@X_ERfBJqAZn@IkBTt
@GyE^v@Xi@y@cAs@Zq@eDg@pEg@kDXYHd@NoCh@b@MkF]rA{@iAEtBeAOkBuTNuG`CcL@`G|@oCCvAXSp@~BKsAh@C{@mAWmETmBXPImDJa@AjBjA_Ei@]
EaDx@mL_@mEnAq\[{FfA@hAmBbArDFsBb@nBp@wAPfEJ_@R`@L}BV~AJaA\d@LxA{@lAjB~D`@wKxBfA|@fDpC~ChDv@f@`Cb@qD_@_D{ARc@qAIuFg@mA
[Pa@mDWv@k@yE]jAi@kAMf@qAmAaA_Fw@h@gAyCZuK_@_Bq@RoAsK}@]WgCi@h@m@y@cC_WFmEe@l@cA{ENaFsAuMHeN_AwHp@cJu@kFl@_Ck@}T\dAt@U
eAkCGaE{AcEE|@Qa@OqGhCu^z@Lk@cBbAaCs@wJoAp@s@wAw@eMzAuFv@TE}C|@eCnA|I|@`AmBgSd@JUuHVb@Di@g@mKz@vIZm@eDs^`@kC{AsFr@uAi@
KRsAj@v@b@aBx@Ci@w@n@sIqCcCy@cEGiRf@_Cd@~@Bo@sAeEvAgGe@OAoCzAwM?oLl@cBe@mEbAwB_@oAR]HbAJe@d@rAb@S`A|@qAwGj@cA]uAr@q@Om
@b@VA{An@t@[{Ar@bAVcAOkWvAKZmBm@?CeAh@iFWuCkA^Sg@p@gDRt@`@MQu@rAiD]REo@p@qBG}Cv@w@u@aBbAsJx@oBPpBRWToDtBiCh@Ph@cEeCbAa
@wBdBcGy@cAz@sTXa@NpCT_EVbAIuD`BmHiAShBiCb@jAi@r@rAnBLo@ZVSmAt@Bm@bKhAaIbAdABpAb@G}@bDf@JCfFq@dD^uA|@AW_ATeDl@vEUlCR~@
\}Ab@~BIxAyA`@MaAAdD\gAz@b@\_@RwAQrDhCkEA|Iw@h@NhAVa@`@j@XhC\uAl@d@^rK@aIZWFv@p@mDRfA\g@X`CFcCf@Yf@zA\mB^dCPkDlAcCn@jA
T_DRdB@eDbAnCR_D}@iDRUNr@f@mAt@kHMrPdAdJwAtELh@`BqC[tEDg@h@`Dz@_CJtGPoFf@jGNiKfBrSGgOVu@L`Gh@_IA`JLNLsGh@bAVwBGhEdEuVl
@nSL_@JoOSv@UmHrBcPHz@b@_JHtJ^mEPwRHmADbCbDww@hb@??~heAib@?z@mhAj@aD@u[v@kZJkNCvDM}Gm@jLKyK}AtbAAkTk@lLQaHq@~FCjRGb@?s
B_Exh@`@oQfAiJMXG_\`AuDi@qEf@_EYy[_@_CSfIOqQq@iBq@wNyBjMs@kEqAnSeAez@g@lJOoFi@dPGoE[dDKeCWn@CsPe@`HNkE@cDGQaCj`@c@iCIh
SiAvHuA}OBbTw@bFWz@y@gBk@h@u@Ux@oF{@eFv@}NRjBJ_Gg@m@fB{MKoC[jBPuDq@_F[bGk@y@~@}Ec@gCr@wBBwDy@`B?kCm@`FJuEg@`CUcB_AbIIl
Oy@mHbAyPcAdFcCeXjAkJw@fCkA_JDcSa@bCq@c@e@yGfAuHq@mh@Tea@e@cQOq@CfBo@iFr@c@GgQmAp@m@uDHs@`@x@B_D^dBFs@\TIqBz@`F@iB|@xA
Ha@u@aOq@lAMwBg@pBU}@LoE|@yA`CnHF_AZm\u@wHEmSdAaCe@}OYbEg@JCvEWwB[d@Q}@G~Hm@Su@x@OzF}@\`@yMe@_Jm@rDIjR_@vA{@V[mAJ}Dl@|
BJwCv@_cAm@qJc@c@{@z@RkFlAjB\{@SsEh@oAg@}F|@sBnAoQe@_EyAH@sA\sAAe@_AxAY_@lAuIt@JQgLx@fBL_@yC{r@w@}FoCwCgClDwAi@gCjBs@h
BiAWq@zA]kBj@qDuA}Bm@nCQgBk@h@_@}@Mz@IiBw@~BKsAYO?|@q@qBBzEcBYUiBbADJgBiCPDkDw@[S~@]_@WaFw@PEaAQZCgCg@x@gAk@V}Cg@\QcDS
r@c@a@b@gAy@aA`@m@k@?_@_Ck@Hy@kFZkAiAiB_AqHjAuB_@dC|CjIJgALf@b@Ym@~Bv@Xe@rAxBnEGfCt@SJpBp@cBr@bCz@cA]eHV|Ar@Em@~AR|@t@
Ew@j@DjCp@_@Rd@Jo@Nb@}ApBKvBf@o@p@nBr@iAYjDj@PQp@p@u@HjAT_AJlDx@w@f@hAVkAd@tAKgEh@pCPeBj@r@f@qFe@z@]cAM_F^pDr@mBZhCjBk
HbAXdAcC@fBd@B\sE^zCb@SGoC^J^wAFdA\{@t@`FUaEp@cAZfIPaAXZ[wHd@jAFkAX|@LgACbDl@o@@f@@mDpAh@a@aDjANSpBj@Xu@jGVsACdAVuABfA
`@o@FqD^dACsAn@r@LlDXqCNhD@iGp@`ASrGjAqBj@rC_A`@ApBn@e@PhE\qE`@tGP}FnEzj@BuADz@Bm@Hv@Fu@Nb@a@xg@\`@c@bEfBmDDb@bBeHFqPt
AtCV~C@i@PdEoBvb@`@rDrBsYb@Op@pQkAtLcB~FbBeDI|DdA_CtAkLRh@\]XgC_AKb@gZR]d@b@h@hBFbRf@{GSoKpAkD\z@XwCLbDHk@LoQi@Y[gIhAg
D?qHhBoSNoQVvTXyLTjPF}B~@nAR_Eo@e\dA~MxAmDJp@W}Ep@Fh@rCTsDCgHcEeUu@oKCjAYaO!AQ hgN{v_@[\j@lCS`D^UFk@Q}BD{AWq@!AQ xqMw~
^Qk@Iw@NJ@f@H@HODb@FUJNGDC`@OLGU!AQ ~cLge_@EBM^^GLLHEDSIWCDMOMP!AQ v`Lq{^FAGTYTCQDQF?BIBBDC@B!AQ htNpqJX|Ad@PGkAp@dAj@
dDStJu@zB^bFsAvNFq^WqBe@|BOqBQv@m@_HNpADiCZa@`@`AXeC!AQ tpNl|KAgAHtDTeFJdATyAXjDWTKxBUk@m@lELqI!AQ |pN`hEAEELCq@GIIjAD
^DCFBF\@uA!AQ pnNliLO{BHoBZzAJu@Hl@MzEY{E@bEEk@!AQ rmNdfL?UFrBAHGg@?cA@B!AQ |nNlsEGMk@zHXfFJMSdAVi@HcP!AQ fkNlwMCO?WLX
FGBDGZC@CCEI!AQ hiNh`LQ_@hBzW|@hEv@j@`@kAIeJM_@M`Ao@gByCyN!AQ ftNfgICWq@wDmAsFs@~AyAiB[^_C{Fw@yJ~AgTdARd@`H@eInC_DtAf@
HnCf@aAtBdf@Ix[}BgEEaFVn@!AQ veNtsHAYWeBARVvBBK!AQ dpMh~BaA~@}@e@YBMVPp@t@r@^pD?sCR_Ap@[E}A!AQ xhM``MEIGb@@RBBHUA[
!AQ ~gMxlMCe@Dc@P`@LBVz@S\K_@EJEe@MB!AQ zgMhmSL_@Hj@Ef@c@h@Mg@^u@!AQ nfMxpPC_ALo@^fAAhBQVIKFu@SW!AQ lfMxrMV}B|@jB^oAVT
m@vGe@r@WyE]rCCyD!AQ pfM|hQDB@PAZIXGKAQLm@!AQ heMhdREQ?SBe@FN@TGd@!AQ dfMfwPY_@[^HxCx@gAHVn@LQwBe@g@Of@!AQ rdMnfQEO@a@
HHDNG\CE!AQ fdMpmQPQFlDKMW{B@OFA!AQ tdMddBRQ?v@MTSDKc@X]!AQ jaMbnATa@Bp@Mb@KHKM?QJ]!AQ ~bMzsQr@lBAxNeBjVo@uLLe@TdBT_Je
@zA_@{BRmBz@hACuBm@XCy@~@i@gAoAA}BLy@z@xD_@kGR_@JZBtBJd@DwD!AQ b{LzyJESOBCHAj@J\FMFu@!AQ b{LvuMOwDs@iD]`A@rBh@Zi@dAf@p
@d@jG\e@KmE!AQ jxLxxJO?EV@`ADLL@Pa@QgA!AQ xwLvTCqCWMU\B|@^~@LB!AQ dwLd_M@c@[i@EPDpAXU!AQ jtLj}JCMK@ELCVJPD@FO?]!AQ duL
`xMLcDOu@WDCm@k@lAD`CLi@HbBXRP[!AQ xqLnfMNUNoBIGLg@GHEMi@xAIr@L|@NQ!AQ `qL~`KP^HGVNBZk@R_AjA?mAr@uA!AQ `eMp`MU}O{@{CcA
FGs@eENKb@A]oD|Dy@FaA|CwAHn@vKdAsBr@x@`AYR{Hp@yBNxGh@t@`@gHz@Hg@pBh@~FSzEN`Al@yDIvGj@q@_@nDLj@h@]?~EPm@`@b@p@oG_@cB]jA
JkE}@gBx@eB@}Ep@jGNcKd@~Qj@uF!AQ nlLf|JLk@AYKLELAb@DH@C!AQ zeL|tKECE@Bc@EB?EDe@H\EPB\!AQ nfLxcLEGCDMg@GJA~@Rt@AYHTHSC_
A!AQ daLndLCSKSMLC`@BFFENTD_@!AQ neL`oL^q@e@wCc@]Cv@k@qBi@dAy@iA`@nCxBrC`@@!AQ h|Kj`LPANZDCWy@ECIHGMCNFXB@!AQ jzKt|KH?
@QGy@UDCLIo@YIBbAL@FRNEBVJD!AQ xvK|rJCMUh@EVFLFKNu@!AQ btKnjKSW?HNXATDL@ON\A_@GWGE!AQ vqKdeJUiA@KFLNBTp@Gl@OAAY!AQ frK
dhKHOd@fBEh@VV]zBg@wAGLGu@]QBsA\h@Gq@b@^KgA!AQ vpKhbJKi@BKLX@d@GI!AQ brKxfKBQMOHG[}@KFQ_@E^Gg@Gr@OFDp@FMFXT_@^h@HODf@B
S!AQ bqKlfJFjCKRO{@E`@UIA`Aa@_@YeBTENXPE[iAPFLiAJn@@aAX`BNs@Eh@!AQ zmKrgJJe@ECDWAYD?K]EPDj@CIEBD`A!AQ bnKt{J@IDF@OIe@I
LKIISEp@HE?SDXJEBB@d@BM!AQ vkKf{IRn@Sv@GEEoALQ!AQ xjKjbKCEILCb@DJHCDFC{@!AQ ~iKvwINWNXMzB\pBMd@[c@OoAHaD!AQ diKv`JTaAW
m@KJChAHXF?!AQ fiKrfKQm@UWDh@b@d@AI!AQ pgKl_K@SI_@E?AI@r@DHF?!AQ rfKf}JMDAiAUCT}@WgALWDLLKCk@\`BCHKGFXQUCJHzC!AQ zeKlt
J?YECAICJBVCHEK?v@FMBYDI!AQ zdKbtJ?SDDHWAWGGIPA^DR!AQ ddKroJ?UFGFn@K\Ke@@ID?!AQ ncKllJFCHXOl@Hf@i@}@Oy@CsCL@HQDpBHDDMF
VMZESAf@T\C_@!AQ |}JvpIGAGDGICHHDPZFYGK!AQ x|JfwIBU?_AFN@~@T^GXIHEIETIMB{@!AQ xyJp~GEk@LM?}@Pu@GHAGGLCE?^OXEzAPL!AQ fe
Oru^RwCXbDMjDm@lBLeH!AQ tfOl_`@Jo@EhEcAbL|@}P!AQ z~Nt|]ZkBJx@CKy@bETeC!AQ z|Njm^AyBUt@e@jMXhEb@qQ!AQ dsNvc]A}Ag@bJf@oG
@H!AQ lqNjz^FiABGDPKzB?gAGV@K!AQ prNnxDCMs@lFDX^kCElDa@jBLfBFw@Jh@PmBN{F@d@DSIkAOr@E]LsA!AQ |nN~e^rAqDN~IoBrUy@]y@{D~B
gT!AQ tbNza\It@EDERB`ANw@@yA!AQ jbNnk\@YD\UhEIgBVeB!AQ vaNp{\EL?dAHgACK!AQ laNhw[BKHd@ANAAEFETCODu@!AQ `cN}``@LQV`B?bH
j@pC]i@?vAEyA]pCa@eBQv@Uw@p@qDFsI!AQ |`N~d]Iw@Fk@DCB\GhA!AQ |_Nh_\BQJbBEz@QJFyC!AQ ~`Nng\?{Bo@zB?lBTpAX_E!AQ x_Nnp[BGK
t@JPJlBCJEOOVKKJcDHQ!AQ `_Nn`\GqAKfEJb@NoBGi@!AQ ~~Mfl\CiAG]IXBzBDHJw@!AQ j~Mr`\Cu@MbADbAJqA!AQ v}M|{[Hs@@a@O`@C\@XDC
!AQ v}Mpt[QtABNFKHTRsACUMj@@_AGL!AQ rzMrx[GUHwAPi@NGEnACEMdACIGX!AQ fwMgy^@KV`@?`@EJOe@C]!AQ jwM~k[To@Db@]zCMy@NuA
!AQ |oMp{X@m@Rd@E`AABAECHGaA!AQ hpMhqXYtCRbBXaAJ_CAW]_@!AQ npMpyWOh@OhD`@S\kBIaAGICJIS!AQ zoM~{UIi@GSBbAJP@W!AQ bmMfuU
GKEr@r@fELg@EqAQ{@A^YyA!AQ dnMhlV?mAk@}BUp@FzCDYDPVk@Nx@DG!AQ `mMtnVI|AIgAO^MxI?hD^l@NkE`AjC^}CKcFG_@]Pm@wC!AQ pjMce`@
i@d@BNJDBGXj@D_@HICc@IAEO!AQ tjMt{Wu@_ABqEbAqDZbCRoD]{AbA{Cd@b@EhDgCxO!AQ vaM{lLLOHHLfAAJYi@KICODI!AQ p`M}sLCACXPTJMBB
?GY[!AQ `{LdSJIVo@?v@Sf@GICFCc@!AQ ryL~O@_Cd@j@\bBWJKe@q@vDMqAJgCPj@!AQ lwLjd@IGCLJx@C\`@{@Ku@OR!AQ |vLcSRERd@DjASRY}A
?a@!AQ hxLgbMFVGx@UX]FOe@ZOVg@@UL?!AQ jvLiXGOCcAFSLIVLDj@Sl@SH!AQ bvLea@Ec@BQHQFNATM`@!AQ fuLef@Bc@BQH?@FALQ^!AQ zuLif
DRURJEvCU\i@sAB_AXW!AQ vtLyGTKVd@ZNk@n@WCEuA!AQ xtLucADA?d@Mt@@eADS!AQ ntL_eM?OBAL`@BRGHEWMUD?!AQ trLqdBDmATdAj@Vg@zBU
a@IiB!AQ feLgjHDGHlACVOMCO?IHVBi@Ec@!AQ b`LkvOD[V[R`AIEKt@UTIQB}@!AQ ~_LyoHHG@HDxAGDIECMBmA!AQ z_L}{OBYNv@APKNISAi@DA
!AQ `_LosOD[FH@PG\QK?KHE!AQ |}KegREWJo@L^EVMN!AQ ~}Ky_RBA@DIjAGGAWDc@FK!AQ l~Kkw^k@|@?@F@LKFJXs@KM!AQ h|K}qRF?@JBKBJ@X
EJQ]?IBI!AQ x{Kw|QPULVBbBITYa@?yA!AQ bzK_uRDm@LXEbBM_@?o@!AQ ryKcaQHa@D?Fn@CXIJKU@]!AQ vwKqsR@oBXYZx@CdCW?[u@!AQ twKqd
SJY@p@_@LM~@IDIQFq@JSR@JU!AR dfIxjLqCfB@`CMcCsBh@Rn@uCiBc@iB[bCOuAg@^lAoAWyAcEaAuEgJc@ZRnAAPWkBkBUe@pEwA|BsB^qCaCaAyGW
h@wAeBmCTgCmEaA`C[eBhAaAYaBeC\hAfCgAlByFXWaARTbAaGy@_Go@_@_A|@gDwA_@l@Ls@Y|@yAHf@wFeBqPiAyCuFqDqBLJf@oAtAeCa@kEpGSe@yE
HIw@wBH!AR nuI~kLJMB?@B?J!AR ~gI|kLt@_Ad@OZ~@RwApBkBnByEb@kGv@j@VxEu@tL!AR `uIhnK?OP^K@Nr@K@?JJZAJLT?LECGPKO@_@KH?EBYF
EMCFa@EEDQCc@!AR rsF|aKLID@K^QLD_@DCAA!AR h{FncK@MLKTN?HI@?L[O!AR,BO rmC|bLUOMOW??IGGI]g@ISgAIMy@M?CFYPGBW\YBKC_@@oBTs
ALKJDHIF@TSRBTQH?LEaAOSQcA_@SM?WHMIS?cDXGRY!AR,BR x~CftI?IFCBKJCUIESHGCC?IIB?GGIN?DCICBONEAMRCHG`@ALKl@UVJVADD\?DDLGVC
VJBDVDGHHDCHF??HRNALGBZHHJGJH?@BGB?H@BFADPGHLF@BEBHB@NEFNF@HV@HNAPLIALFBEJLNAH`@X?LLFEHNNDPD?DOFELD?BEBCTDLPADTTDXZFTR
@LPVFFVHL`@LHNPHX\NHPP@TFL^F^b@HX!AR,CL rmC|bLb@c@fE`AJL`AdDTP?LXHEH`@LPAHQJEH?RMDRDHr@PLAJGP?PKlAQF@V^^BPEdAs@ZBFd@NL
IX@PNJP@THJPP@PJJADFj@LHTh@VALLBXZ`@DRLVC\L^?FTLNFAHJJ?j@MP?HGPA`@@PHDSJGLHRBFHDLIV@BNENNh@JLFZBRM?LTLADG@?DLJXDJCh@F^
STEDE@WJMTFCPBBPIZCHOL@PQNC?DF@XCNMJQTFHLHCNBXSKMDSTI\HDFRBLGFHd@??GBA^@PGHNANBLV@b@^TBHLHG\Lj@FF\HFFC@OHIBFXK\@^KHJD?
@GHDRCPJAXHBNTJBHCD@BPENLF@TPDVA?PL?NHFGF@DEDBAHDIJCFIDHN@NJb@QLBFAJJL?fAc@^@d@ITWHAJFHAJN?RHR@PR^PD~@CJLHCRNFGD?BVILD
BLCJBRENKRJP?CP@FV@POAIDCRJALZJLARTXIPKJBNCRFLCVDLCL@JGHND?LKLANMVAFGH?FDBTFFIJ@J\PJKN@HGHNJDt@GZFFCLOBe@JWT@B\VJBQN??
MJQN?HPDBBCAGJ?RSXRHRRIJBFELJBG?kADm@BGRIJPHDP?HJANIVFXEXFPGf@DFVCHc@CUFO@UZS\a@DALNFVPCDj@FJBEHFNBLIJ@DQPKZ^FZP]\A\M\
@RZBVFARDHKJRN[JABB@DEVP@VX?VFLB@DIRB\V^NJERa@v@G?LHJH\JDh@ERFT^BZFPLLLDJJH@DOVBPKL?XZNt@DAJLNFNQLHJ?Rc@PMl@CNMTABGAQQ
]I[HS?GMUHi@PHRQV@LB@HLJHCPWJJ`@DLRHWPEH_@R_@JELBBIBiKV{A@w@RmAJiAH?!AR,CL nuI~kLP@!AR,CL ~gI|kLjL@!AR,PY |iCpfKDEH@@M
Ze@BONKFBDKN?`@]REHIZe@LGRi@D@FELg@FEP_@J@ZU?MJSBi@BGDANo@A}@j@gAJKJ[ZY\cAZe@LcAZYIWLSDWDCBUPWTONELOVBZd@BEJNHCHNDEJJ@
ID@Vj@LDCDJGDJL?NFDCNDJKBDFA?JT@@FF??HB@FEL^FANFCFNBFNF?HIL?GQCaBL}@Ng@?a@N_@ASKc@PYK_@@KPQFKAESMQCQ_@Dm@LGFSU_@OCODCG
IE?MWIIYB[QAIMCOWKEYU?SQe@GGCIBQCOBEIM@ME]HCKMB!AR,UY t{DfgJLCLD^f@JF^M^CF@BPXGTHL?LJPBNPLQHAf@LFRHHHGNAXFXQ`@R!AS bxA
di`@?CB@@NNPINEG?MEC?U!AT,CH ahHuz@HEDMF?\X!AT,CH {cHi`AOAKNFLF@?JHFBPOl@QBGv@!AT,CZ wnH}hBEFQF@LCVIFEVBNJNAt@Yt@@ZYpA
FD@RI?CZFFh@BCZJBHNN?@BGP@JELHHDNEr@EHC@CCIHK^!AT,DE yoHkuAHFBGPBPNIR?`@@@FCZHLZHn@J`@PVHCZa@LKXR@YHIVFHABF?LO\IAACGJC
AATH\KN@b@CBECBJJEFF?l@DVAf@NL?ZFFDA?LHLGHFT?RGBKRCECDBRIb@DF?JCDEA?DP@HEFBRVD\EEMC@XGDGCIH@FKD@VKHLRAX!AT,HU {cHqcBOY
KI?k@CLEMEFKKANEAADIAGIMHIAAEBCK_@G?IIEFIBGj@Q_@BWFG@MEIBA@GEc@CDOAIJCMQCGK!AT,IT waHstAGj@@p@ENE~@EPAd@GZOLCLO?GZCAKD
KQE?ABVxAGr@FJCRDZHNRFFHCv@GCEPBVCN!AT,LI ceH{z@IGKLEAKF!AT,SI {cHqcBFVN?LII`@BVCPF@@NFFBHGL?`A@JFDCFBNPJNf@HHGFCP?r@G
RGdA!AT,SK wnH}hBJ?NPPBDKHCBETEJSJ@DO!AU `dE}sXbBoDL{GxAi@Qy@j@]p@l@v@s@GkA~G}Cc@x@`@RpAiDu@KLj@w@[oD_GeBm@_@aA{A@nBu@
b@l@fAWjB~AvC?CtAfAb@YuDgEaA`C}AnBTv@`Ao@yF|@BQz@z@wA`Ae@c@RWVcAxAAN|CaDrDK`CyB~AeEE}E`BoEqB}Ea@v@q@oBx@e@`@vAb@s@w@gB
|@PvBkEaAQRd@g@LE}BiCuDi@yIw@cBoATqG}@aCaCiBFwB_BsAHyEeGoGgBcBF_KyBmDb@wBpAUa@eF?Fd@gCTUbAgF|CLl@sBrCeFXp@L}AnBdB?u@n@
T\}D`@aEdDGw@y@^iB~DVZWTa@@g@VGFTt@yA~CuAAy@`AyB[wCd@Vd@mBhAkHHkAdCoAd@dAlBU^aCp@wDAHb@u@Mw@dAgAa@YlAeF|@r@nAxEVEf@hBn
@`@sAv@tAnDTbFg@pEn@rGrBd@`ANfBgApCyAr@g@dDgDlFNt@eExFm@RgBkBkBa@Hd@kA@w@yAr@@M]o@e@m@d@sAeBQ~@gAPpBjBqACZnAm@u@Df@]c@
Q?jBfCeAxAXrBgAt@\lAkBzBb@n@mA`ABd@t@Cw@b@b@j@h@cAGmA`Cs@B~@\ANJk@ZX~Cq@\fA~An@Oi@VEf@z@USb@bAjApAg@PvApDfBf@sANf@h@a@
Qm@N@B`AfAOeAbBt@ETT}@H_@pBx@NBp@bAQk@^n@DNN{Ci@{C`Dg@nB`Br@{@Lz@n@cAf@tC`@o@d@l@PqAB`ADd@xAnAy@a@fA`@l@jAeAu@hBj@CJz@
|AUe@W?WfB`ALcB?fCc@|@h@Hq@x@p@[Jx@^Qb@wAlAFm@~@xBBkF`CfAR~A`CjDc@bAjBrEfClBrHS`BhCnGHnDa@@AJdGjL`C|@Al@gCK\j@|Bz@nDW|
DjA|GmD~ADLh@yA`@r@ViCh@j@R|CyAHz@oBh@hACkAL\\hFiD|C_@fEeCxGk@xFcCjH@fAbAUjAfDYhCoHLaGeCuDMoCo@Ai@uA@aUsDeCyCiJ?_GsBsI
_@wM!AU dmG{{[qDBoAo@z@KGSoG\bAbIgBxJtCI|C_BZaA`@P}@v@nAOhCoBDoAFx@d@OJuD_BGVy@}ACt@_@i@QJ}@Zh@d@eA!AU tsIa`^GMN?f@N?F
[ASG!AU zmG{w[JCTJEJKBNHMNCCFMO@CCFGK?MMNG!AU h{Fu~[JILZK@@p@ENMMBWMYLU!AU |yFa|[WV[@AVa@e@l@k@BY`@NEOVECVLPWT!AU hxFu
c[FERDRh@i@Jk@CIQM@Pa@j@?!AU nnF_l[HI@NHJELG@KEBK?O!AU |~Eg~YS\N^Mh@_@C?v@b@rC\L\e@OeBRm@a@a@@sAQM!AU jjDi~\?Kz@P@Jo@?
SEDK!AU ziDy}\UF_@@IQFC^HXAAB!AU |aDsbUL@iAr@q@DGGBIj@G`@QLBACVO!AU d{Cq}\fCx@PCFFk@Tq@WWJc@k@WAQRY[d@?TQ!AU |rCmp\NED
Py@l@GQNYGGV@JG!AU p`CspUVHDFEDBDM?YW?CJA!AU zqBoq[FEJFAPQBSRE?DWOADC@ILBHKBB!AU veBihZPBBRMJFJFE?HRDCFNR?LKHRF[C]YMy@
JUCG!AU laBwwYBENFKLOB@HOEBEM?JQR?!AU ttAyrYB?@FHEJF?FCAMD@DLACFS@BIMG?EFK!AU rwA}vYEEFn@KFSUQFCQ_@GAJRDANSHQGF\VC@b@z
@ETVEUR}AWI!AU dhA{nXPQFXMb@Jn@IJUI@Wa@ACHa@e@f@ILMT@@Q!AU hfAcuXd@L`AdBw@zAyAXl@aAWk@RS_@Y\Mi@Ij@u@!AU hdAuuYMADF@AVF
@FPJH@NR@CDBAKUQUIAGWE!AU vdAa{XCEI@KF?OICAEFBREFDBIBBJCPDc@T!AU taAcxZFCBLFBCFMFGAIMNM!AW smAntLJOLGD@AFABAEQZQ??AHI
!AX kwJi}BHHELISJXMFIG?FDFRGGTJSCENABRD?IFD\g@TDGKUHDJGWODGKFDDINISHI?_@Ne@JL!AZ qdGsnHnF_E\kCr@]YbBj@nA|Bh@l@Y`A`Ak@V
tCP!AZ,GE ydGeaHXVBVN@LGEEXKVw@PS`@LBRHBO`@OVFd@If@QXGIIl@GHAh@\p@!AZ,IR eoFmpHAPFR?La@b@I@BTKNK@Sh@MBKMCc@IKQDMXQDIGK
e@u@x@KPBB@V^v@FXRVLd@VNDLANXXHPNJDN!AZ,IR {qFk_HQrACd@EPI@CDYPA^[JOXg@PAJ!AZ,RU qdGsnHZVXPP`@D\RH?HNJJ?D\GVBLGHAVGTGD
O?YRCD@N]XMXMDJ`@ODCT!AZ,TR wvFawGKF!BA kkG{lBBGAJFQ!BA,HR mwG{uB@XELIHEEG@AHMJDDGD@LD@?BITI`@JPI\LPBLS^FT@PEC@HE@BJIT
DB@JIXEB@DC??JGDRTGv@BHLF@HTH@BETMPMHAHE?AZDP\DJ?HDNGHHDALOCONOBKDAHDBURGFBBKN@LEXUBOHEBK\c@LEj@_AJUDYBCPBHCNULGRe@NED
N!BA,HR _iGgrBMj@e@fAQHATDH!BA,ME _iGgrB?IE?IKK@WRGEOFICEQ?SSBSMADQa@C@ASNMGOSJEJMFGMFMEM@O!BA,RS mwG{uBKa@BA?UDK^HZXF
@BHPALDLIB]NIHOAEJIHSJP@`@GL@HF@f@m@TIDDJ?AHDBMJBRJD?B!BB aqAlrJE?MTSH@Jl@EFOOU!BD iiCskP~Ae@iCkA~BFm@KHm@g@NcAMM[`BNg
@}@bAj@?q@uAWh@Im@a@yAn@wAo@u@fAP{@g@LC]jB?|A}@Hs@gAy@bC{@K?WWbEGjCkA_AJ!BD _gCs}P\GP@FPGBKA]BCC@EJ@ICG@AGB?!BD wjCuxP
XGNHJN?FE@MIg@ADO!BD elCuzPTQN??HIJODKI!BD skCmvPLMp@Bd@d@UEJNcAQa@FIPa@ECKx@[!BD ymCquPFE?PFJJ@GDCDSAAWDK!BD,IN khCsa
Q]FAGE?mAN[?KJU@KLo@DUEM@OHc@HSA?FJDOFPXORj@CHDHPXNb@KPPBPFDKLc@JOL?BF@^AGJm@FECADo@VG?CGIHIOMCM@OIAMSC?k@WIJGBECEM?@O
JE?GSEO@BMKB@UGIS?IIk@MU@?MHQCSM?[b@ALIJIZ@z@HPGLBZKd@JrAELBFCPBr@]xABPQBs@Ec@HWICFEGAFGDWFAJK@?FJ?ABDDBGDDBGHHJBGH@NE
BBH]j@[HC?CECFEBKRHHRQAEHEBB@FKRHJKLDPC@IKKJEAYp@MB\LBCEADURGALNPJ@N`@HBJAVNNCJGES@EZ_@J?PUF[GMA?@EFGJ@LGH[HHFBBAERFFE
\BLCVZ@b@TANMFDPNEPPRDHKREb@iAD]IEHONAJLL@FKFDLAJJ@Lj@F`@c@CIf@NFADOCGF[VTR@RIDITD^IDDBGNE^ATMHB!BD,MM khCsaQdBA`@IHLU
HCXMFADFF?FVJV@VS!BE i~HwNo@wBIm@!BE a`IkY@CDCDGBA@@?AECAFG@CB!BE,DE gxHge@G?CIG@IUECAMCAGDU?AXEFC@MQAPOJAPGB!BE,FR st
Hec@?\DFAHBPI@IHELBDI?EF?PUf@@TKDKEIN_@QE@AFNZRDHh@G|@KAEMMD?HYMAF@DOX@RCZHJCFYBEDATEBDVGPa@FORB^JNCRQRALEDK@IEGHQF
!BE,LU gxHge@GFAVFBDLNDBFBAPPDG?DJ?DIHE@GF?DGJJBABH!BE,NL e|Hmd@?f@CFBFABGAENC?U[?FKKG@?EG??ICDGAIr@ONDR?`@IB?NKHMAGHP
VC\?KM?CFN\?PABIA@HDRNEA\!BE,NL c`I}SP?FG@UGAASFa@FE?[Ka@KQGA!BF,BJ ucAsDBKM@GEHYM@GFGK@GQBECDA@SM?DKACM@EKE@GIBYB@FGK
o@DUAKo@w@m@S!BF,CI e`Ana@NIHMCSDc@N?CGH@?EHCBD@E@@AEJKD??BJEHBDGCEHSHC@DDA@EAELKIODIGAAEPA@QLGG??IMCGE?@EOKIBSQ[AUGGA
SDI@k@BGAEJCOQLABKRIBS`@OXSBISM!BF,GH iz@xOQNMEMJSMIDSAMFY@QIINE@ICEIIP_@Lm@MIGQB?wFEGDg@?uADEGMD_@D@FIMGAOGIMEDKEIKCD
Y!BF,ML e`Ana@_@IIAGB_@I[H@BS?Ia@YM[?EG_@@GN[CMVAYSUGOEaAIIAKIAEOIDMSI?@OYFQKWPK@EWDMAGSIYBa@VICASIBIOWOKUCBCCHKHJ@AFa
@b@q@?SS?Cg@q@DWCGDCCHMAMLKEIBIEM]Dg@KGEO]SQIO@YTu@EOy@GE{@i@eAQu@q@{@EK?q@NGMe@^{A!BF,NE e|Ak@PFPGb@LHAp@m@VHJGD@PQH@
X]JBBA@a@FCDWLQLEVq@@DCHHDKb@bA?DYhAyABw@QMCK@[TQb@GF`@FBnAy@FI!BF,TG ucAsD?j@Jd@M?YbC!BG ieGcnDwAz@Mt@m@w@?_@aBAe@k@B
eAOQy@C!BG,GR kaGgnCBo@AGICCMDGEODg@EK?OEEEUBKCI@EACM?AEDQGEAIFIA[EMVMDWJM?CGAAQJi@R[Gu@GGBYGYFMKo@MKIDKAADM@EJI@I_@FK
?K!BG,MK mgGujCb@c@Pe@BW\GRMDKH@JJf@AN@@B!BG,RO kpGsqDCfAQn@[LFd@OP@p@IPIFKj@B\HXRvBZj@Z\NjAI\Ix@@p@Kn@FT@f@QrA?\GTA\J
pAGLSCEGEUKAEVUj@!BG,RS mgGujCCMYUI@KPUAIGOHMYAa@QIKSMOKCE?ER]\Qh@c@HGLWHc@IMe@UCKO!BG,TR ieGcnDCh@FACXBNHJe@v@AHFHCVN
TDVAFBFAXHLBCND?\DHH@DA!BH ubD}zHDGEEFEFFr@@JDa@RQCUFOE?UFA@H!BI,CD xZwvDgAJe@VqB@KESDKEK@ILIBCHSFCJIACEC@!BI,RW ~M}}D
CJMLAFHNAPNH@FOTENdADNJ@RHBCRFVELDPMBGCKDMf@DNR@!BI,TZ xZwvD@aAQI?MS]QIQS_@K[SCEBGQ@SKI?Yi@E?CFGGIO@KGESCSHMI@RCPC@IPF
HQLUEQMDRE?q@Y!BJ yf@{ORbDJr@!BJ,NE chAoU[RKVBFCDWJa@d@QHALURHZJFBZABBBBTR?PGHIHNHA!BJ,NG chAoUZRZDv@e@DKJ@ZGRBPIBGRCd
@LEV\NZSRJRBRN?JHV\?BNH@VT`@Cd@LFRCHDNANr@BBDv@CNFR?XEx@JTKf@@TMJ?@Hp@CJBJGJJVCJBFIJAJHt@D!BJ,TG ye@cIGAE]]FKJODEHODME
W@WJAS}F?SDWGMDaB@QDc@`@[BKHYEeADkApBc@EY@UOe@G!BL ynBxgK@A?CGEANFC!BM miEfsKBEB@AD@BBELX@BAHC@?AE?@CB@@C?@B?AEEI?DC?@
ECKCA@DA?IK!BN u]unU?B@@HA@FFFCB!BN w[ogUAaAOg@}@oAIa@^V!BN,MY u]unUNKd@K`@?VQF@Op@u@L_@?!BN,MY w[ogUFWNYVGR@?[VKNQFC?
GU[YIC@BDC?WMC?GJc@BQDOWAQME!BO,BR lcAzqLAc@D}@Hi@EOBGNDHAE_@IOCUK[u@c@GMAc@HS?GSGUSIUMIAOIC@[GEEQa@_@SYGUGCCi@UcADKGO
@QCEBCICFCAKD??EHS_@Y@I\SXFn@KRHFHRDBF^ALKRBHMVEJFN?FHLEJDHKHBREBE?EBGJ?FI@BT@DIOGD?DGXGDEJBDCDi@TI@CIENEJa@DCRBPQ@SDA
EMHOECBODCCIBIMKCKD[LW@INKJU?OMSBKPERK@K\[@CC?EOLIFQ?OJIBOEYBGC?DKR?h@o@NEEo@FSK]DS?SGECMNE@Wj@_ADURCNKRDFH^ANM`@I@DPO
xACB|@jAaAzCQLsIIM@IRAHDDCh@Z^EHBj@KXADCJ]HEVe@BMASBG\AJMD@JEBD`Ac@FOB?BR`Ch@@IVABLdC`AD?j@s@FF@JZf@!BO,CL llBlqLTAd@a
@`@ECGLS@OF@JLPK`@CNI`@?j@ONFVOFQ^_@Ta@HGFJp@d@D?P[NCZHAJJZFKN?RIDNJ@RORi@VP`@AH[~@i@x@Aj@Q^A\[JBPINBj@Qt@DLW@]OuA
!BO,PE llBlqL[@MNALSISe@GEE@g@e@QGK[GEIDYAEEK[EEW\BZEJIFgBh@e@QEIK?IMGA?GECq@l@c@AISc@G@KOAWa@KDMAK]]HMLk@FONEAAMYI}B@
WSGUGEIHWUuHrD!BO,PY `}BnjJa@Cc@FiBtD@vDdAzIxAd@xA`AfB@fFhA!BQ mkAhiLDC@BL?BDHADBc@HEPEDGCACFIFW!BR gX~aIg@U|@YeBNt@{@
bLwAdAeDpAMPt@Hs@fErDp@jBzFvBr@zCOuA`@O{CoGj@VxB}@Tl@TG]m@r@e@o@wAv@a@i@FTs@m@a@pDf@uEaCp@J}AiAv@m@kAHoBiA[iBb@OHUk@L?
a@v@m@a@QXIFFDAe@Wl@OY[T??JJLF@]_Aj@c@c@It@JWw@d@Ee@Of@DLQg@Un@CMu@d@XJOo@YtAA}@{Al@L`AwAx@`A\a@y@e@`@Sv@z@lCZcDeBKs@l
A~@J]_Aw@?}Ai@CfCuLa@yFhDmHpFcG~@cJzJaB]O|DCzFbB~AlAKr@X]vCvB|BpCUZ`@Y`@~@~FrBjAzAyAb@`@l@Xg@zA~@t@Nn@[YTDJV_@DN`@QBPJ
?FEMBGSa@ERAdC\jFi@lJv@tBfBhGXvJ|FdBQlBfEvAFAjE{@HNd@j@SRlAYhD`@x@d@g@~@tDh@BMtAr@tA]RhFjIB_@nA~@c@OIf@p@ZYt@j@kAz@pA?
i@|@DUh@vE_AvE^r@V[Tb@UtDpE~HtD`FnGcA@iAiDkAOHc@oAy@iAFP_@s@Fn@`AsAbAbAe@tAb@[TvAJbCzCtAY`ElBvBrC!BR trAjrF?EJATDNGD@A
HKDSAGNMC?Q!BR voAhpFLCZf@M?SWOD@KDE!BR pPduGUEFLJDVCZFQKCG_@CFDC?!BR `MtoG@CBAFDN?BRQ@GCGQ!BR ~I`sHDATPELC@MGKK?EFE
!BR tEbmHJGND@HE@@@GJOGAO!BR bDdlHHE?BBCVF@TM?UMCI!BR zBr|HRB@PR`@M@OGUi@F@IEJC!BR xB|~HrAPlAzAHd@i@I_@g@q@?k@]Sc@VDYM
PW!BR Zx~H@I^HPTJXo@]OQ!BR tB|mHaAG]bKp@`A~@]Yd@|AHB}@H|@bA@nAmAeA]z@SDkAm@GZc@k@EV}@m@CJgA_@\X_@w@PKw@aBa@!BR t@x}HJQ
i@w@Q@OVJb@^NRC!BR RlvHSQQo@FUJGVTBr@IT!BR On{HNO?WY@EFCVDFLA!BR {@vwHQmAFWfAbAFXORCp@_@DAu@OM!BR o@~yHAIKEQDk@BLJXCh@
TFSMC!BR {AnyHNCBI]i@S?GFFHFAGHBPXJ!BR sC~xHC[YOEPJVPHDG!BR eLhzHAI\QJDHNCFWJSCAI!BR fjDtmHFIZDVPLAHL]?GGIDCIOFICEQ
!BR tcDlnHUKMJF@RZTWME!BR ltCtyGGFE??GM?IN`@ZHEEYJICCG@!BR toCrrGBC@DAHBNCHHFG@ADISIEBI@BBC@ICEFA!BR,CO nYftLcRoBQHOAO
PWFOJQIWFMXUTEL]ZuCCCo@KWBMGEGUPWCKF?@MGQOHECO@EEGJEASPEJFLEJ?n@EFDPaC@K_AHe@?mFGDAHI@ADc@QFADM^OFSGUu@m@Qa@HOjAk@`@If
ABGi@!BR,GF qMjtIDOBA@BJM@UHKAWHKCEIC?IEMKE@EU[BCF?Ji@AMQWRUDFB?C_@HYEKMKSa@YSQGGDCGk@OEIE@[MO@QOCIgAk@OCEIG?SSUKKS
!BR,GY cK~_JDPELL`@IT?PSPLZENNTNDTR?f@L^CLL?LF?VIF@LGJLLF?HVTEJFCF@ZLHBLENKDEFOx@YN?FGF[TEF@LGFOECToACS^S@m@PeAEQKK@a@
SM??BICSFUa@MCGMSCGIELUJIAMPQ?QIQV?RGFBTGDDDEFG?GMWKaAIE?MTOF@HGDNVCPFDG^@X!BR,PE lcAzqL@ZEPA\Z`AC\SPLTgF?KCAIME[N?KGB
SKBPNLXf@ZVJZNJHRBrDYGMDINQAMFM@GRAXMt@?nAa@WCKG?IK[@SPa@RIVMJW@Wb@]JM?YLMTM@BGCGO?MXc@b@CIMEQF@OEMAQEEMBYNi@I}@mAC[OO
QCe@HOJGAg@Qm@_@c@Ag@M[BMa@?UIEYg@QCEK?OS[IG?EQYCUCC?ODEEKB@ASIGAQDECGICAGDIIGFGGIDIGCFG[SAEI@EM@QIGHCBGIGFEIQFMEEDCN@
PUMIAGLK@GIIIA!BR,PY `}BnjJFGBFD?@KTCHQLBd@EBCEAAEJKJNFONHHKCA@CPDXCRLJGb@PHGNBHELFPBHE`@JHIBSEMAUNI?]DO?UCKBADUAYB?@I
CAHC?CGI?MECFMC?IMSMASRKR[?i@FYEARSb@GLSP?PFb@CFGN?DGNCNBLIPDXALKLCh@EFIDg@EKCa@IIWq@Rg@NMLWRNh@MZLXAd@Pj@HTEp@`@`@?
!BR,SR qMjtI@NKBCCKBAFFNCFQRMCP^GBJTCLPN?h@DTYp@DDR@HF?HPHBONGTU^?JRKp@GNAX!BR,UY t{DfgJ?GNK?SDGEIBIAE@CCMWIGIAq@Xe@HA
BIb@e@Ra@`@[HMJCLD\AA_@KQKEAOO?AKd@k@PEBIPIP]KKLKPWDq@TSRG\e@PWEK@GFGDSJIFSRGPKTCPOT[Nk@NQ`@d@NDR\RJj@Er@DFE?IHI?E
!BR,VE o_@rzJDOj@M`@XLb@b@NFd@E\LEHh@\H?h@RXA\LTQv@HTPB@b@@DVB^IN@JFFRGTy@p@MRANRFBFS^BRCTLV?Fm@TGh@Dl@[TCPLBLO`@QVUXi
@XWL?RH`@EX?`@Un@UT@PHFAFk@B}AZ@VFHh@X^@j@LHt@F`@h@NH?FC?UEAHPZPHNXCTHJBLJH@Vh@J@XPLN@HFFLAFEDI?WMMBIJ@\LZPNDTHHEN@NIV
sA|A!BS yjCfhMDQEO@QLWGEILGXBA?BK`@PD!BS sbChkMKBUw@PYES_@UBI~@XFRFrAUHGI!BS slCnmMFDF[NAFTHBBLJBDNH?BPJ@Y_@EU][KGWDAD
E@DCKE@RBCBPBC!BS smCtoMPMF?EEFSAIDAKME\MJCLBH!BS crCvxMJKDO@BETABCAQ\APAGKDCGFE?IB@JKDK!BS snCzrMVCi@ZEVMXGEFI?FBCDSO
LOEOBQRYH?DM?DFMCb@[f@S`@EL]LMBB!BS qtCncNd@HAh@ASQSLZGFGQCABZ_@DOTg@s@HINXJKLFc@Yp@QJNCO!BS kvCtuMNC?j@C@IUK?GLg@TCJK
?MTGEHSPCVOj@k@!BS g{CjcN@ECE@KKWCN?VDLDDBK!BS cyCthNIGVBAYYRu@[c@H?_@~A}@f@Cl@|@m@RDRYf@KO!BS i|C~zMJI\H|@?SNKR?WGGG?
DDG?UKW@e@h@EVOZ?\YG?KL@CC^i@@U`@e@!BS ydDhjNQ_ACgA[AHHFdAGf@OLRHDMTZARWd@d@m@C_@!BS egDleNH{@r@g@Fa@p@P^EVd@Zc@gAMM]g
@FUj@GFCKm@fAAr@FPCY!BT,CN wiDqjPAUSHSEQO@Kg@SKWc@WQWGc@ICQ[E]DOGOBENE?GGC?GLg@DANTH@?SCQJo@JS?OSSCSJIFOHk@BALB
!BT,IN wiDqjPHDDNPHHS\CEKJC@QPO@E?OGYHS?UDKJ?AOBYEABKEg@EKKEMa@Vo@@YAy@CI?[DSSW?KLG?c@KYJIOADQ?KGES?OLI@WIII_@LCF@p@CL
IJQDSKKAGLE@?M!BW,NA dnB{|CATHPC@@LEDRj@^`@@HSP?LLHCNRVPb@F@b@d@JTADSDCAUJIL?D]LGFB|@v@jHBbBvU?F@?dEdP?!BW,ZA tyC{{BXY
JYPWZOD@NQRCHMD?@IDFD?JIDDBEH@FKRAAELEb@AJG\P\XJ@TC\BZOO_@AKLi@I}@Fm@KSWCEk@EKSQa@SEQUU?S_@WE@GKQ@KKIDSMI?CCGBQEc@e@DG
K]B_@AO`@m@BI^c@AMDCCa@V_@AWNg@@a@Qc@Ba@Ci@EMQY}@Uy@[YG[@WqA?WKMUKY_@K]mBYOGDEAEK@GI@EG@AOE@GSKIDAEIBCIW[K@GGIDIKGEBAI
C?GUSAISMAMSIAIGAIKICO?[Q{@GEAOKGM@QOAYEI@Y!BW,ZW dnB{|CPFVGLGLQr@Wl@q@b@KTWNERBZOz@YF[DEFBDOJGFWNIBMHGLk@@SJMBSZMVA\@
EM?q@FUXBVETDf@@n@i@XML?FGDGBy@J[CQ@MTo@Fc@DCTHNEHM?YVU!BY,LT cpIyqCF[Iy@BYEWLQ?WSy@DGCSGAMFGGCOBa@IQOI@_@IQLQ@HBEBFFE
@YEUOEOPBZCDE?MOQCKUQDUAGKK?MQEu@OOKAEE@a@CGDYSKI[EDE~@SIEGK@MOOB!BY,LV }zIeeDEIBSEOW_@?a@FUGQDQ@]YKGQKGOYKg@BG
!BY,PL _aIqrCGHSDAEO?KMEFGEMAGIQFGJ?LKB?RCAGh@E?CBk@k@Oc@Ca@KYMIu@@KHOEQPiAh@YDGD_@F!BY,RU sdIoeEI?INICALIJKGEDOAEFAEC
BAMY\IQK@KHGVQLELOUQCCG@_ANKBYAu@EC@IO]MKED?WAEABA[U?CB?HE??LM\ODGQEH?LINIh@Dh@AXa@SQB?HGDIl@Qd@WFSLG\YUIJ?TGBOh@G?IKI
BCUCCID?S[HY`@ECMUKFGGABMAGJBTKHCPI@ETG@Mt@FPCf@LR?XPf@QXUEEKGJMdAF`@HHERMDKL?j@HNS^!BY,UA sdIoeECjABNJLGXBb@F@?ED?AFJ
RF@?HNNDADH@EFD@HN@BFBCBBBKBBHKBDB?@EHEXTMb@EFK?O`@Br@DJAPGFAJHXHFALDNQPK?OLERJNFb@HHNBGDAJSFCZFXUNAFPZ?VIVBDL@JNEHOIC
BEh@DL?ZKAAPQ@AD@z@Ib@Aj@GFAl@GRE|@@rAEh@FZDv@?`AHNTLXr@Il@@VDFLG@B!BZ ibBtjPcAa@Gg@k@]K??CABQIAEBBVF?Cy@SiBFa@WQVyBi@
a@BNr@c@K!BZ,GT inBflPxCAdFP?aA!BZ,MX inBflPYAECEOTc@c@[UEKOk@SCE?e@!CA eqHd~VED@FADCDGAAFFV@BHA!CA gxG|qMeAuCSJK|@IHJ
oAmCeEoD_MmEiE_AhGx@uGqEwF[sEaBq@wAgCIkVXaFPZ_@cJcByDq@?u@mA]iIeBqEw@{@m@rB@mBOb@CvAKl@CuCc@pAGgAg@hAk@sAy@dBEk@UhCG_A
KLfArD_@K?l@]uAi@Fy@nDRjAL{BVnEr@n@\~Cr@j@@~@m@iAi@lDWGz@sCq@AIcCoA{ET`ARvBEv@kB}Ls@vH}@Vb@dAa@o@QBbBvCoAaBBhBi@c@`AtD
uAcBNx@uA]j@dAs@ON\@d@Si@c@xCEu@Cl@_@W?vBOZB}Ac@jBWwAk@nDb@sDa@h@{@kBqAhF[_CcAp@FhBQgA]\f@nDi@kCCt@u@eA`@lEkAuCa@`Bg@g
@FtDs@cCUfCYaA?lA[g@SbAu@OE\JU?PLJD\m@[JLNjAc@yAMjAG}@OpA|AhAXq@EfBt@QFm@Rg@UrBh@g@Sf@j@^ToAXbCJc@N|@f@w@p@j@y@Um@vAdA
n@t@|Dz@ZkBDl@V^t@m@u@u@\P^hAZNTt@|DeAkEuA_@iArB~@nEa@vAKyAm@Jt@e@Uk@e@UOf@M}@OhBkBg@Ub@AfDQzANyFe@e@eAl@mA{Aa@j@v@`Aw
@n@MxGe@p@Ko@C|@c@}@FnCU{@g@l@FpBw@a@gAnEt@xERg@i@xC^nBU{@_AvJx@fCtB_@`@eBP|@n@SrAdBIiCd@~@RqAV~@x@aALj@@wA~@fA`@o@[|A
x@ZBo@vApDbA?|CcIlCsAfCAnA^xCzExBlK|AmA@aAPn@t@mATr@Zo@Jd@~AYZy@X^dBwA~A|Bv@eA`A^eB|At@jAv@Dp@_ANMJAqB`Dr@lD_AsBeA^iBv
DHhAUoAeCbD_Ae@gBBsAz@}Bm@s@HGNY~Ox@hAeAy@aCpNwAfAsArDoAlLz@dGSWBt@Rd@Df@wA{AyGxCCdEjAHb@XuB_@o@~C}@cAuB^wAg@Ub@wBaDm@
VCy@U^w@oCi@fAHcAYZe@cC]`Bj@{Ci@fAO{@c@P?qCg@nBDsEu@wC{@JKx@Bg@}@fEb@hCa@iAc@tH}@XpAyG`@mLg@q@g@|@J}Ac@~@WcAj@ONcCe@n@
`@oBa@{BgEiFe@bL{AvD_@rH?iJzBmMeDoHgAvDIeGz@m@RkDo@^h@iDsCtDRhBIRQuBOz@PqBAh@p@}@_@eAr@Pv@yAaC{K{As@yAjD}@UL~@w@bAi@sG
m@TAfCk@}CwArKSoEk@tSLm@Bb@`BGr@{D\bCXoA@nDfCl@fA|B|@Er@jE]_@mChE}@DGyB_Bl@wAdGhEzDg@bAwAa@}AhEP_Ce@cBk@hOeAcEK`C_@k@N
kDkCpH?e@aBXsArCRjC]l@a@_@FrCN{Br@bGRiBh@^B`Ed@Yz@j@L}CTn@Ls@EvAtAz@nAsCp@sM~@lAu@}@VtC^F?}@d@tBh@F?mBWs@Dp@c@[GUl@s@l
@b@EkAvB|GCfC`Al@b@iArBWLRCxCp@yAmAbDHaFe@TDnAi@s@^hBq@AAhAcDqBv@jD{@gAXj@gAnGb@m@A~DjByBOiDn@e@J\OnCoA`CZ\`@iARbW_BlF
ZtE_ApAK`CMk@o@\m@tC`AzKdAjBRqFSv@EkGk@?WsDh@NNnCf@AJ~GZk@n@dAnDwDA|AUZDk@_@^|@^rAoB_DrGRqCm@RM~Aw@`@t@b@gAp@?`Cy@bA~@
lJUdSWrASuAa@X?_BSb@UmEqBjIN~HsD|ZGjGrAnAFnE}@mAK~Am@DMa@WF^~C@sBb@`CP{ADlBf@q@CfAPZEiBXfAi@~CoCpDcAhDd@h@b@gCPbD`@Ev@
|B]l@Co@YGx@hHlBlBoAB`@PFNYQ_@RXMVN]CMVf@OLd@O[SFLbCDe@p@bBP`Cp@mAGtD^}A]pBkCmHSyDLUi@qAi@yDYe@]r@d@r@E~Dx@z@NnGJk@hBj
KoAoBc@pCx@?\rGd@wAWlBd@yAN~Ax@iDsBpTu@jB[tJ!CA gxG|qMuAmF{BgA_BaE_BkIoGuIsDiS`@kEh@aA@bAdAiAfBzEk@xBl@|DPmEx@c@e@gDxA
Tt@zA@qBnAHzAy@NuCTv@z@_DG{B^Nw@gDf@Eb@_C^j@B{AJElBrJ?dDf@[NTMz@e@Gj@d@Ql@z@GM^zBtBCdAt@RcAlALr@uALoAeAZbAuDsIfA_Ao@G[
wCKrFPdAwAeCFx@a@Ce@j@l@c@p@f@hAbEMlAQ[K@jAtASrC!CA m|IrkXrDRyB{@^cAvAfBDgABjAX\j@y@G`BbAqA}@|Ar@Hh@gAOy@Fm@IO@GJ^Ax@J
EV]JGi@bAh@HnBaDeBw@YqAXPJk@j@bAXkC\c@TKaAzEpAaB~@GQqAzBfABQm@i@Mi@l@Za@Yz@COq@qA}Bc@P^]bAr@B{AJh@r@u@J?aA~AnAjCzAWqAk
Af@LGcDPpDx@x@AaC`@`CdAsCWXJcBg@_@ZcARjAFgBX^UkBQDM[_@R^Yr@f@HpBd@sBEOg@KIUp@XDyAe@k@c@NWc@dAJRd@^Be@oCzA|Az@mBOcAc@HQ
c@Wb@J_@LO`Ab@HoAf@p@m@^TVn@iB_AgAhARSqA`@lAv@_@!CA mhHlqIOCNFA@CAJL?EB@HFNR?WWOKA!CA elHxmICEBENF?CDPEr@SHJq@GU!CA wt
H~uIFMDL?[GCIa@ICE@FLABHFBJ?LGC?J?FF?!CA }tHhrIBEQw@CHE@GLBLH@E@CLBBDG@JNC!CA ahH|gIjDvAH~AsB@hA|BuBkA{At@~DhFL`BWn@kC
_GIpC~@`@G~@]a@RpAe@iBBv@s@a@GFtAhEk@dHd@pDcAr@{BcFHdE}@aB^d@Hq@qB}@NGA]P[@e@_@r@?m@IKe@jAQiBk@p@}D_DOp@i@}AS^{@iA}@eD
LaBp@f@K`Bx@gAfAdA_@Nh@Kv@nAfDfAyBsCn@LGoCh@hBb@`@WaAr@x@OwCf@Kk@?BUC@CI@C`Bn@cBuDv@@i@wAd@mBfBlCPwBx@nB}@wE\SjAbCMx@b
@u@Fp@E{@f@~@|@kA}B}BxBbAZYkAgAt@[!CA _aIn~WJIDDE\a@TQ]VQN?!CA ccIz_XT?CWMBi@QBh@NJDCFHBU!CA udIvqX@GB?BNCBB@HOCHHE@DB
CIPECABMBIEHS!CA edIp`X@GIIWA?PLHPG!CA ieIp`X?CEH?`@NL@QD@GIBEFBBGACK@BEOI!CA oeIv_XASDLFC?[CCSH?D?LFTBI!CA ufIfzWV?Vb
Af@ZBb@g@KOQc@eB!CA wfIzbXGD@FCCFPXEHIKKU?!CA }gIpbXD@@^LGERDBDSECNg@IEa@NDB!CA ohIluXAE@ZVSAIEFE?FOCKIAEDDNAVAO!CA kf
IjaXWSe@FULJJBEPD^IPL?Q!CA ygIxdXT?HHODGTG?CJIH?GIPQ?h@eA!CA shI~`XFERCUKUGABFH@NF?!CA ojIbgXL?EPUP@FCCCHE?CG?I\_@
!CA ceInrXIU?`@IQB\OVCUQ?P^]JEd@_@LATSc@M~@IiAMBKhABoAk@f@TxCVODkAJl@d@i@UGP]F\~@sBNHf@w@U?VUKI!CA ehIddX?Mo@AKQhARAa@
qAI[P[xAdARHOW_@COU^N[DG\l@DIATXMLm@!CA }jIbgXBCA[Y@QHANHERPLG!CA ylItdXPDCLBTGDc@]XQ!CA wkIziXNDA`@]\On@SNCMEd@OA`@mB
j@m@!CA ylIhfXB?KOK?MU?SQAGI@b@HZFDf@?!CA qnI`nXMWG@?GBGJ?BSXEIn@MN!CA yoI`mX\sAp@}@ARBB@_@T[RAORDNPE?TWL[n@Y@?\Ee@Aj@
e@f@IG!CA gpIjnXGWDA@LNPFAEKDCUa@WTENTp@LHJ?BQOLIGLa@KE!CA qkIr{XIXMa@I^H{@m@rBKQw@p@u@MHaBb@N_@q@Pq@l@NPrAB}@PXW_Ae@O
]RYgBpDz@L~@HOIjA!CA ctIfpXI?BHAV^FIYMO!CA uuIvhJB@CFDJYGLl@AHTM?[G_@CCAF!CA muIfnXBGKYWUM@?Dd@r@FC!CA g}Ih|JIMGTABCEA
JHD@JBGANLK@m@CL!CA g_Jz~JIFBVEj@JQDU?e@CHAG!CA {_Jt}JBOEbA@ABBEF?PAACBBi@Ef@AKGF@]H]BJ?g@BJ!CA ibJd`KTBVs@]A?f@MSAUEF
KMAb@RT!CA weJh`KCGCZ?NCG?UCECFAKEH@JHJDRDIBg@!CA }fJpaKDKH?HZKPE?GI?EDB@CGI?G!CA _hJzaKOS@UHDAMFF?CB@BLILC@BH?B!CA eh
JfbKIQEB?HIA@NLRBCAGFQ!CA qpJznLHGP^D?CLDDAFUMMJ@q@!CA wtJnoKHWDFBVGNEC@IEDMK@I@@DE@H!CA obLj~SBSBJA^OLE@?GN_@!CA adLf
bT?E@?FK?GGDIIKACFFXBDBIB@CTFU!CA yeLxbTECBUTO@\FGDNODAMCHM@!CA ogLtgT?EF??JIf@EFGBH]EB@YBIDB!CA mkLvsT@OHKBf@Af@Ms@
!CA gkL`lSNKBFBd@]tAEqAJe@!CA wlLpzRK`AJFLx@VeBKGCB?YU?!CA }lLjqRAGQ?CKWv@Dl@HINHTEGYBCBFFSMa@!CA ynLfpRJIPDGb@MJSWJS
!CA moLpyR@ED@FFBTAFIQETEEAYBG@@!CA gqLbvR@CBDALHF?RFFCFEGEJ@KGIKd@GM?IDCCMPe@!CA kqLxzQ\}AO@GISLF\KrAPY!CA _qLzvQBGJH
BUYSQJ?W\KLP@k@KWUGWp@C^HZTPFE!CA irLldZDe@DI?^HTIVBNOm@!CA kmL`rQpAdGsBfRw@mFw@Z^iBc@dAy@wAtBuIr@@c@c@dAk@B{B!CA qvLt
zTBw@@vAKh@AEBg@B[!CA swLzrRFm@Y^@g@Sz@?j@DGRAHg@!CA csLnuRqAZNdBqBvHb@_@U~B{AjEw@}@m@PaB`CoCdAiBjHErF^k@JtAdEgBn@iBv@
`BSdBiDjAeAdEO~Ev@aEFfBn@eB[vDx@`Ac@t@r@xA]QAl@eAeC{@fJThAXh@P_@Nj@Q]XnEo@qBaACo@zBrCpUh@nAf@{AzAhEd@q@QmFf@xBP]WwBCsN
hB~SjAeDUoUlAsN@zQ`AhQhCeHTeNhAX`A}BFf@w@iY{@sI}AuCRs@h@PTiHXfAH_@RmLgAqFMzAe@w@ObAjAvDgAc@i@|AZwDk@R]yAt@mBs@i@n@a@Uq
A!CA g`L`gMxBjHhCgEZnNh@uCl@hAIk@f@IIn@a@XOq@g@jAo@|HZVXg@l@`Dr@b@bAyAb@gFc@}Dq@Nn@cFc@i@o@fBScA~@s@]cAnAD]{@YZK{BlAPf
@qCj@@SuAH]l@l@BmA_@Aj@iC\tDlAsCU}Ab@l@j@aJTf@pAoEjAqNq@ZWi@iCpIU[Nl@[_@BjAgCfElAaGoAj@xCqGy@d@OShAo@NuEdA_@Mo@o@r@YNZ
kAGs@kAfBHq@qBnAhBsBBc@qAC_@|Ag@_Au@dE]uBG~Bk@]Y^Gl@n@[k@h@`@f@c@Ma@hBr@G@Lw@h@[e@XjAc@a@U~AMgAOnA]e@^vCaAk@BnAo@ZG_AU
bDUcAj@kBb@ICqCuB~Ch@gDu@vB?mDOb@n@{Bd@NReBu@iBvArAoAuHXhAp@BHvB^`@DoC\lBO}B`@zA@wCZdBp@gAm@UUi@p@XCy@Rf@Q}Ax@u@o@g@Ib
@Ci@s@dAFiAq@tA@iAu@^|@}@FkBc@d@@w@Or@MFPsB{@zCR_FW^KtB[d@?iGMtAMqA]n@?hA?wDuAbDXbAf@Wi@vA\?\\aAEr@nBg@@PP?x@]sBq@s@Wb
@jAxBu@_Aj@xFu@sCN`DSkBIpBFqDa@hBKoAYvB[[`@hCgAwAPdC|@Ke@p@i@_@DfA`Af@gBOjAzASfA@cA]m@Kz@Ia@Ct@ZPBL_@ITv@i@c@Iv@`@|@Gj
@_@qBHhD_@sFJ|D]WE`@^z@_@EI`EOiDa@lGNeIWnCW}C_@dCh@`C[HQoBCxA?oDKjFOq@j@eMg@Hg@dSe@cQiBhCKdAjA`B~@hGiBkG@nE`@NVlCY_CGd
A]iAg@mGi@Si@|E|@jEoAsBp@vEpAr@f@x@gBiAGbAh@^N\[Q@n@e@mAUyCe@y@_@RzAdKm@oABxByAkIoA|GhCdDy@aAOlAr@p@Dh@aAgBDr@g@OB|@h@
XTd@BHo@i@Bx@G_AQCa@eAIAl@hBg@GNpAt@Tf@rAg@eAOxAi@cB^vC[}AGpA[cFo@DIbDrA`D@l@iAoDh@lFoAeHo@r@s@~M~@|D|@uHSvJTyAZ[?a@`@
sAJHsAvE^NZqAUpC{@u@J`DWc@a@l@b@dAf@aBa@pBp@\^tBYe@Ml@@{AWnA{@{AJjAb@dABZcBaFe@lAm@CSpB{AbACbGn@jFFcA^Kc@pBN~A`@_A_@zA
^lAb@wGL]YjJdAmHYxItAa@NwEPdBt@{Cq@fGd@BLlBbA}GrCb@_@dABu@YPd@dGDjAA^{@kKoCxHqAa@}@bBqBmCyAmFKt@@rKjAvHdErFn@AD_Al@jB`
@_A^n@r@e@LmKt@kDQ~NlBaCz@sEy@gHx@b@n@yCWaE`AuO[uAkAjGbAgHp@{BKc@cAdEn@oQYYy@r@UbCm@uCZr@z@wGjACNMIa@Ed@WaCR`AVgBLpACk
EVxA~@mEh@nEbACoAiJJa@TnADgALz@EqAR\j@cBEaAc@z@FuAbANTiD|@I`CuCfBzC!CA mjMvoUnD~Vv@b@PtDxClABrEjAzEGzAqB~Cs@lFAy@@vDyB
yD{@^K}B_@jAgCyEsBdEi@{R`A{KXz@JIa@}Bj@Hm@{AAeGnCcL!CA woHbbWAAOX@MU`@HAFGDBDGDBFCBICIGD@O!CA esH~rWFE@BC\CBOACSFGHA
!CA }uHbjWI??EHMHi@f@m@U~@KDOd@!CA evHrvW^GFJ]x@GUGXKk@BOLE!CA kxHllWIIGBJMRGHVI?IHCE!CA {wHrmWLKQBGHCGMCON@LFDPCPU
!CA uxHtkWAM@ABFHGIOGLK?ERHHJK!CA iyHnnWE]PMR?OK?Ec@VIVPBBPFG!CA g{HrtW?IDKFN@ZA`@Iq@CE!CA u{HjvWWe@G[NURTC`A!CA cnHva
Wd@`AsA~GMRk@cAYMSDn@RHjCYr@Ws@_@^Rr@IOWGDbCu@{Ay@pCRz@w@GF~CY]k@b@N_Bk@E\~B_AfASkBhB_NlDiCn@gDpC}B!CA axJ~qKFIO~@STCk
@FOLECULJ!CA cyJfgLNEXVNxAS?w@c@?o@PW!CA e{J~gNBCFV?KJrAMOIkA!CA i~JhtKa@a@IFIMCZGMG`ANtAx@}B!CA eaKryKDC@@GNDFGZM_@@G
@FBAAKHC!CA _bKvvKCYNQGGNEAKLKDRIj@ILQB!CA edKnnNv@HpAtAw@bBw@Io@w@?m@GQ?I?C\s@!CA weKlqKIpAFLFOD`@FGHaAIWEDAUEPAWCD
!CA ufKrmMJKCrAQt@EWBWHE@gA!CA kfK~uLDKJb@ChAg@f@C_@ElAEWKf@VuC\q@!CA uhKt`OLaAh@NfB`FH~Bw@l@}AgBSuF!CA qjKrcNTBPjAgAv
BMSJKAkBD_@\[!CA wjKroKWd@?GIJEE[JCHJTXUBDX[Lk@IF!CA ykKh~MB]R^Gv@e@zAEUEVEaA`@cBDL!CA {mKvtKHYCQTm@COODDNGTIU?TMIBHEN
HF?FFCIJJT!CA ynKjfNFo@Se@@fAHL!CA crKpjMBGH@BHFA?CBHDA?PUBCQGD?EERI]FEDD!CA mrKtxKBSBh@GD[q@IE@ELDOWDGFJDSHl@@OBD@^
!CA }yKbdKFF?YBD?KFA?LF@IJFLIE?^CEEHEC?MBACY!CA qmKbtN|@zDm@nGk@UIlCm@?tEtLWhAiBLTlHwAmEcBl@m@q@qBCgAi@_@yAX_Ab@WLt@~@
mAu@kAbEkPjA_@XjAW{EdAmC!CA q{KfrOF[BDLYn@e@Ll@SNQl@m@LCc@!CA a|K|nOKAJwA^aAVRRs@?_AP^Gp@IGBLFE?j@U]AxA[Cc@dA!CA m}Kpg
O?CFBLi@?MMU@\EXCGEP?FDB!CA }bL`eKBGVz@?LD@G\?OGCIe@EDAm@!CA wcL~kKCGFWDRChAMg@BGD?AM!CA }dLtmKAEYd@@DTJBK?e@!CA {fLni
Ma@PM`DOIGXRTH`A`@[No@GoE!CA uiLj}K@WFNJ@EdACF?UEI?a@EE!CA yiLb|ONa@t@G^TFf@Wn@MDKUQ\i@o@?a@!CA aiL|sMzBFn@hBLrG}AbAmB
}BPkI!CA _jLdlNFSDBNh@IZWCAk@DE!CA qjL|oMHKFWDJFIAMMMYj@?NH@!CA akLjjNERGK@]MIGtANk@Jt@HDBe@G_@!CA ukLzrMDM?u@IXG?ADCT
HRFE!CA sjLvrM?KDPLKCd@KDSdAUBU_@Fk@d@q@JX@K!CA ylL`hLLeAAp@OlBEGHqA!CA woLrtP@GDXGFCADLEGCHEI?DGCLVI?GGAWR]FD!CA mmLr
mNGy@_AmADSS]QRHnANQb@rB\j@PYE]!CA _pL`sPQSCHK?BHFAIJLh@F?DUHGEU!CA ypLh~MRARr@JOFFGfAWXWEIUDoB!CA }qLndLDYDF@f@@K@BCn
@ECCc@GEBO!CA qqLxgL?KYc@Il@DABWAp@Nl@JcA!CA irL|hNIAFWO@CQTo@`@rB?fAa@}@?c@!CA irLbsNDqAQw@QVCj@R~AOJ@x@LWHBQ~@LPB}@T
a@MQRCBs@YVAK!CA _sLdkOFa@AGEHAACa@G`AFJDI!CA _sLtzPEAEFKQ?LHFDj@Lc@EQ!CA mtLn_PBcAI_ASd@D\M~@BD@IBv@Vs@!CA {zL|}L@a@P
LTtBCVQTA_@WIE_@JeA!CA _~L|fMLYFf@NGDLKj@KASVIi@BM@CJFDJDGSe@!CA {~LreMJOLTEl@EFMU?e@!CA a`MxrQBMPJ@PANIYANE@CW!CA seM
||QBg@OSENKGALVp@FK!CA chMt}QIs@DOHDEUPOTZ@r@Y`@OM!CA }jMpbTEOA_@Du@DHBfAGR!CA ekMfmSJc@n@LjA|CROwAfDe@vDm@wAN_K!CA ak
MrxN_@cARiN^sDxBeFZ|TUtAgA^QjC_@_@Yf@!CA }cM~xQZnBPeAd@bABkATv@Rc@f@zEInBKT]]CPb@f@d@{Ar@hCwD|JWbFcBbEw@aDhA{BCoDw@BNu
Ay@fBKi@R}@Cu@w@rJUmCb@cB{@jCUm@PmD]a@DxAOcBp@yBm@{Gl@eD\jCZaBjAjG\GQmFR^XmAT^YaCv@k@!CA ulM~kRDkB@dABk@MaDe@cBEhBd@|F
FO!CA _mMhsPhCjGDq@xAnCCzLDiBv@aAtAxCHa@AdFa@sA@lA}@GkBrBYi@oBh@D{Es@lCc@yBb@uZ!CA opM`bRBYIs@QWCn@Rr@DD@C!CA eqM~rQLS
BPEhAI\K}@Hg@!CA _uMvfSTVL|AWjCy@iBJsB`@c@!CA ksM~fQt@PFlFgAzJmAgDEjAm@{Fv@sFrAo@!CA ovMf{QCc@KHKY?KJHJg@S{@S|ALJPxBPS
@FFWGq@GJ!CA qyMfsV@YPDLPDREf@Ku@ICGFCG!CA qxM|aS?fBKcACPKSOeDFm@JpAVh@?t@!CA {yMpmQf@g@BxAc@`@GsA!CA wyMjbSO{BIVFdCTl
DHy@MuC!CA eyMl_Vk@iA`@fF~@|CR_DSqAu@iA!CA wzMblNFSVjAVw@GjAD\BQDRO|@o@gC?a@!CA gzMrhSAkCUmC_@f@`@|IRyB@L!CA _}MpkSNHD
YHHAoEQaAg@|CHr@M[ERLbCVu@!CA _wMz_RV[a@vAP~@Ju@VdA\mBOhBj@WDlIGnCe@b@EoBW|CcAyJf@jVWp@OmDa@p@VcEKiAK~B]q@QvB[eB@zCa@Y
?oChBqGQeBa@zCBkBGs@MrEK_Ck@dFYmGn@qBGk@_@b@OqBd@}CzBSVhALoB^F!CA o}MjxR]iEEO?nCNj@LbBDeA!CA q~MpoPUx@PxBl@mAFk@E}@Ud@
Ua@!CA }wMvqSxBxBZ`N]nAbCrUu@nKmB_UI~Ij@pFYo@@x@[YCEEc@Iw@ItCn@XQ|@FTR_ATZRzBi@f@h@zAo@jBI|GwAyOP`Mu@cNK|Js@sBFiHYzFm@
sEJmCt@g@BqHp@kCTbBEyC~@i@FsMi@Oi@rFk@qCw@vE{AcIXaAPv@j@UXkBp@rAHkDf@lAU}Dp@g@]u@a@r@QiBVqCt@i@!CA y~MvlULiFMk@YnAFzCP
h@!CA usMfpNPm@GbETi@n@VXxHQ`FgApB\a@b@`@LxC?`Ce@Rh@`@g@dAd@L?fQw@k@Wn@dApD]|He@m@p@nC_@lBu@`@Oa@MvAkAcBu@X_BxDTpMQuBq
ApLCcCk@dBSqE`AaOz@zAHSm@_BAoL\yAAzEp@{MCbNf@{GH`E@k@BX\Jc@iFl@c@B{Bd@vB\gDs@g@j@aB]_Ed@uDJr@E{EU|B_AmLHaQVb@h@wIj@Id@
vDHoD!CA i{MxhVLiAi@mAa@jA{@wEpAd@VwDMi@e@N]_Fm@~AC_Ce@dCa@iEq@jERrCLcBFhBJ[EfLtFfWb@{IIeAo@QlA}A_@sD]~@?s@k@`@XmA
!CA ccNjsOGgAOf@Az@Hj@DmAHD!CA obNjoP^tCe@xCe@DIuDZgBXW!CA eaNxkS_@ESvBYCc@bBAtBbByC@NL}D!CA gdNjfQCo@]`Nf@bDXcAFyLCw@
c@_@!CA oeN|cNCCAND|@JUCc@CMCA!CA {dNh_SSNGOEoC`@_DJjDKbC!CA ueNpeUHUTnCq@bDW}CPMVqB!CA }fN~kTj@bGL}Cv@X`@|Ie@jFy@\s@g
V!CA ehNbbS@SHCP|@AZEHSi@Aa@!CA iiNjePDAJTF?FHFVCNKEGc@AHKEC_@!CA giNfjTaA|EtAdQF_U[cB!CA kkN~pMBo@D]H^IhAIK?O!CA ieNn
}Q_@kK[a@WdBYqBqA`Uj@cAJlAn@_CD\NqERrDl@qC!CA kmN`sSm@]E{IXgDdAw@g@}D\cCVf@h@eIx@n@n@iDd@NRtDOdCeAxAKhTm@rB?mHQ_@GbCUo
CGlDWgASrAf@lCi@w@QxD!CA asN~pRVKAgBl@sCWe@UXMM_@pACbCZjA!CA ewN|wQJ_EEk@IRCpAFdC!CA gsNd{QlAcDYuHz@fHf@qBi@gLRiKZlH?c
Mr@nWj@yF?xCb@iBBeIRjGr@aELmIc@nACsAb@mDyAlBvAoFq@u@e@r@JqDUxAEk@}@DOwAt@t@`@eAsAgCi@{KeA|Cb@hAi@n@TdFiAcBLhBU_Bc@pEIa
Bm@X@zDz@aB?lAe@nCc@g@SlIO[eBpFi@bHTbF^wFFzIn@|Bx@{II~Ln@uB?vF^eONnCTuAIhM!CA maOx|Ja@zFIc@PnFYwA]vDUoAGhHGo@v@nW{@oMe
@dTThJVcCY~DOa@`@rKl@sE{@`IGhQHr@hAmK`@bD]aAaAfKAlMFt@h@aK[pQx@qDW|I^iDRxFhA}Ph@}B_BjVr@yEExFKc@{@nKIo@t@pLj@iLR]k@tTz
@|F\jODyMb@|FNiAk@mLPyE?fI`@tENmENzG^gBu@{^hAp\r@}IkAaK]kTf@jSjA`FReIG}Fk@@QuBB]PxAOiJl@xGHs@WuKuAiJUvAPyCg@mBYaHt@rIx
@bBBcNn@nTH}Jp@f_@jAiJDr@d@[@aJZfDGnFAa@}BpLK|Ov@DR_GEdFf@LZaHtAiCXaEBtG\{L_@qEh@t@?lHToEBjAZs@eAxOh@|JXb@Ds@ZdCb@ABuA
LxAByCu@uD|@tAE_Dc@{Ak@a@Oc@?Kj@p@By@ZlA?kBDoAn@hILi@KwDDm@LvEAuARjAZqAYcBh@~@AwEcBwDIwAzBnHTiAEdFN]YhGqA`CC`J`BcBd@_F
LxJp@pEX]^x@^yCe@g@f@Q]W_@h@Ug@tAUDeEs@\t@gDc@sAUv@TiAZZTeFGaDg@dCLgDi@Ll@{Ew@bAI]~@kA?kDkAtBX}D`@v@RaGx@z@a@cJw@gBToA
eAaCg@hAP`Ga@iA[rALdNYbAEmESpBs@f@jAuGAsJy@aE{@lCQi@FiM]eASjGYyJe@dIKuKIn@e@SCpIYgC@bKf@dBo@iBKnF@{ZWjAIeAC|QCa@QpC?sL
]dGGKb@cLg@{Ji@p@MbHIyBn@oKYyESm@AlB_@aE?pJKwAQfBBcMMg@O`Bm@hAh@eF_Fu_@hAza@MkA?pBcAoU?hKEv@@cBc@|D^{E_@_WuBoS!CA e~Id
sN[eAg@Y\VAf@H?Fd@RF@M!CA otJtsNGGABJJ?DOIIQAEBEAEBMPZ@P!CA qvGz`LKE@QB?@BXMGPHXWI!CA u{GrlMA[[_@B^XZ!CA u|GjjM?Ej@LFH
@jAOWG_@]e@!CA }dHvyLBELJN^?NC@]m@?I!CA e}GpvJ]w@Q\[]@~Aa@AjAbBIkA~@`AErAeAqAVt@ATa@aB_@g@Lb@mAs@q@GId@YSDn@bEtD|Au@o@
mF!CA kaHnbKj@rBXYNV?UNx@Wv@Q]Kn@S_@Hn@VDMhAUf@MKClAk@KGdAmAsAx@P`@s@XTFm@YE^wAIwF!CA ahHp`KO[AOJN?IOW@b@d@v@DPd@NCk@E
ADHGZKGCMIG?IOKMWBNTV@LKWII!CA kjHdrKD@?\FD@EDB?GDHDIOUYKFD!CA kvHbqKtByF^gDOuB}BbHa@hENjAHa@!CA odIfoNCMBOHLNDDt@MFEC
?OK_@!CA wiIvwNl@GaAjGa@g@CiCx@qA!CA evIpnNEu@^vCESAHEOKgA!CA a~IjkNASUE]B@PLLP?\TI_@!CA g}IdpNOO@Tv@`AMVmAcBu@O\Av@`@
Qg@wAYCOJMEPPDX}@T@AM|A~@oAi@YADL^@`Al@iAYfA|@C^T^q@o@!CA ypLf}N?YJC?b@EBAPBADJILE?AKBg@!CA esLtbODCBLIx@Gg@F[!CA,US e
qHd~V?ikDCCgA?Bm@FQZEr@SR?NWDUAe@JK@gABENEBICu@CEGAAKAqANaAFCBNB@Dm@RETQEOK@CCCi@TQJo@FGDBBYFC@[C]Ui@Kg@@ED@PKBGG}BXg@
E_@FoAw@oCIs@vBqH`DiKt@U`@g@?OKSBOIUBQRHNIF@PC^[KW?m@T]n@b@?_@nAqDFG|IoAhBr@L?ZLV?RHHH@J^d@Pp@LHd@DXGLIb@oAAq@iBcF_@mE
uAuFQSGAOVIAIHa@Ac@T_@sAA}JCGuAeASWI[IACEUw@a@a@w@uA]iA@e@!CA,US gxG|qMAaSG?]QEFKWFa@Sa@BGRKOIUEAGFMCKOPOGQWK]ECIBW_@E
?EJMEEBKMMFOGCGIAKWw@KsCsCCID]^AN]I]AWIW?YKGAIDSVi@JINY~EEFCFFHEJFJ?Pg@Bc@L?FJRKVFV]KMDM!CA,US irLhpZly@CN{AMM?GRoACSW
o@AwBFAl@TPc@N{@\SdBeEp@YND@CAMO[_@wACu@WSa@??]MOEBEPOuAWyAl@yAN?JNFUFDJKFu@ROF_@JKL@@MJAJSVmA`@g@\o@DFFAb@q@ZQX_@fCiC
VTH}@`@NLo@HBNKL??u@b@{AJcAPUFc@RMDe@AWNKTA!CA,US eqHh`W?I!CC bkAk|Q@A@BCBI@?ADA@@@A@AAA!CD rc@kqAG~@HPTHLv@MCDJq@d@
!CD,CF u^ojDYhAHTTP?JILFn@AFQL@DGXKD@FEDBFDABLGJJJIFDFMF@HIHCNCAEFAFD?AJHVBCBFNDHGTFBNARLHGVHTBVANECY^CHFDIDJFBGFRLFC@
AFJJCJLTCDH??XPl@LZLFI\SPDLGNOF@NH?JHAJPLFARFBRRCFFHDFAHFJP?VUz@?XIX?THPG`@INFNIRKDIh@DR?d@UXQA]VGRMLQ`@ETSLKp@BZXd@JF
?LFHZLh@b@^NFRALFF^OVEbAJl@G!CD,CG wTmsB^Ad@DLNdAZXNNNTDVPTFxB?XJp@H\Pv@GXBVKT?ZRp@Pd@F~@E`BvAPx@`@d@dAd@XFZPx@~@VBbAK
n@HfAALGxB~@HLP|@\LXr@^R\`@`@RN^?HKRHVe@A[JKMMIONM?DTLRF^NNALKJBRn@?@DD?@LFBEJBHDAPRSDSb@ULBFF?!CD,RW tG{wDFNNJ@RVPf@V
t@EPDJHBPLFFNRADBJGL@LY!CD,SS yTw_EM?GJMDFJDRAHOCc@D?LKVE\[LENQHELKAKZ]@GCCH?DKRE^PBPHRP?JHB?B_@h@B`@MJBJRJBLF@?JNL@HM
N?VQNBHKFM?CNBB?JINc@BCJQHEXG@IJK?!CD,TZ dr@e_Es@RaAh@y@L_@Ns@f@u@jAa@N[P}@Jk@WOA}A\[Na@JO?q@O[?!CD,UG yTw_EEKTC^Vd@JX
SNAr@TZDBQHCHIOK?GVQAWNALQH@~@n@v@dAr@f@DH@LFFAFDFVBTLDTJPf@DVCZRf@FAFRJNAtANXCDDr@@LJzAE!CD,ZM dr@e_Ex@rJTIP@PF^V`@`@
Zl@DBFCDQFKL?DGJA?IBF^ILMZL`@?VJJIn@AVMJDBHTLN?`@L\@JDJ?RNN?bA]?EFEACNS@KHA`@c@`@SAKBAC[DIHg@KCAFGDSCIUDIMa@dGB?NGNIBQ
MIRh@lAKJBXQJ]DCHIBG?_@VIPHF?FK?QLMG]POR?NGHDJIFAXMDGLFRAVUVs@RUd@o@HD^R?HF^DHN@TFFIl@INDTGX?d@UX@VMT?FHNCDGAOZSFMCMFM
ECDEGQ@JXBn@HT@VLVFDBTO^CIOIKAKFKAINA`@W@GJAN!CF,CG wTmsBAJ[RJP?XLDBFORBTEHDNOHAf@OXPXALHJ@ZDHCZFFCV@LLLl@JLFPCTFVEvBv
@!CF,CM _MgdB]NWDOCMBGCAHO?IGSFGD?HWLAVaCzBYP[H@OGOKRa@DWL[h@MJkAJ_@?KFMRUMSEUDYGW@KF@HAJWNAEGASSMe@KIMA_A]MSu@UGIO?OE
[i@I@OK!CF,SD iu@avCEhABNEVDLEFI@SMQCEDFJKF]ECOQOK@QECDQ@]Ka@DsBdAq@v@m@\!CF,SS u^ojDe@b@a@F]GAFK?WRCNMJ@JGD?LQFIn@MJD
JGAKMGACHI@U^M?AB]UE?MZU\MBCDO@?JING@ANG@Mf@KL?FOXMDOXMDQWS@QFGJ@NGJONQDOPIj@@RKNBRMb@IDMCQIIKIFIEAL!CF,TD gcA{mCIb@El
@FFF^RLCXDDLBBLHLAFFRT@VGHDJ?@DJDD\l@ZATPJFLNBBP\FABXVJ@ADHFFTFCCXD@BDJALLBb@CHBJEFB@?FFFC@DBDRHfBEVDNCLDNPXHB@EFEHWLM
HJdAp@R`@XHDfBJh@Ej@HJ@NHDCHN`@Z\CFFBD^BDF?DFAFOJIRM?GJO?BJJF@JTBP`APTD`@KP?d@!CG j^ajAo@d@EEOLQEgApAUFa@p@!CG,CM oLar
A@cECIFUGWGAJO@?FOE?BE@B?ED?AOGCJIHB?KCEHQKO?KVYK[Hm@BIVYAGBA@MVKMGAIg@JIFa@EGA@KGIC@!CG,GA rWmdAo@SQWCOOMDQXODG@]MMMP
_@KMMG@Yp@WCAGEEc@ZFTMAa@OYFa@@BQLSIIGYJKBKOoAa@AKEIJa@@FKKEEUPa@d@SDBJECGRKPFEKRuAW[YSQGFGb@OFIJJH?BECQDC?SUIGQE?KNG?
CII?CE]AQ_@]AIGCHKFKSIBQIOJUGIF_@FQCKIO@WGK?KFSXB^WBKFGb@BFIHKASOMACF_@B]OQUK@GE?]OSMAYUK@EEKLWHGLg@DKT@PEHCh@JF@TNRA^
LX?LGDOSQ@_@Ta@CMGMDKIE?IMWA!CH,DE ahHuz@[hAA^DTMT?DB?@HM@ELDBEBAFB@BPJLD?DMC]LHEFFL?RGVJd@?XE@ANFHBPCLGIBL!CH,FR khHm
n@FT@EBDB??LDCDH@ZCLIA?h@FCDJLJCYFGFNF?`@t@JBNl@D@HCJDFAb@|@DENPH@HQVHHZDEFBA]Sa@OLMQMq@Di@DEHFNOVJFSJB?MJMJE!CH,IT a~
G{j@HM?KGo@K]@SFM@YIGGWOEGOMCIJCCSe@KGCO?EFCXDFCDMPQDi@BCPJDSLGH@@SOKKNEGIBCKOEQYSKUFICAMDIEIVANS@YKI@IE]@GJCFIFAAOEGO
LKIITCAK@MKES@GF?DM@[OCCJEDQKG@KE!CH,LI ceH{z@?RIEMDOG!CI eZbn@gCqISiDMl@FGFV?HCFQO]oHTf@\iCq@_@l@AA{@!CI y^nRE^GI?CDE
BK!CI,GH iz@xOVCJFJITRP@FUPGPCFBrBUFH@HV?DNNNABP@DFn@R|@HJCXLDLf@TNBHERHfAOFGj@I\M\@AMJ@FCEMFQl@KD@AHL@RGDB?J!CI,GH y^
nRC?!CI,GN o~@|p@LFHRJDBCBDRI|@FZUCc@l@J@OPSNb@d@FDAD_@XSb@ALECTQH@DHBAFMJ@l@FHLAXDPc@CQNBNKATL@NHF?HEp@XIL?PCBHN
!CI,LR gn@`t@JKd@G`@Q\ADDN@FANDt@t@?KJKKEFITACKBID?FYE[DWLKV@@ITCJMGGJSFCCEHGIA@EV?^M@DFC?DRDHC?EHAJDEBDFV@HDADDD^E@JN
?RG`A@FG!CI,ML o~@|p@?KISMII?CGE?KOBSGKDEREAMPAFq@LM?CIKKFQG?SEODOCEMCKH_@E?GNQBQCIC?GFKAGa@LADIDFFAHDBMF@DCTD@DH?DKD_
@QK?KQAGOGk@BM!CK lcCve^@KH?APABECAE!CL dfIxjL]zC`AvAd@lFnETX~@_BfFc@uBh@MTj@Eg@KKo@A{@{Be@v@nAzBSt@Ht@RiAZzAj@y@{@fDH
aByAt@Mk@KK\u@i@}D]rGf@XI_Ad@dAh@GGzAUo@SfAw@eCQz@n@NFtAm@i@yAp@d@wA_@{@b@NBi@_AMv@s@l@lA?qAq@Io@f@a@g@g@j@a@nAJb@z@mC
a@nCb@y@Pj@Cy@l@z@gATOJfBSYt@m@Jh@k@aAJPr@iAh@j@_AaBNHvAo@KAd@B{Ay@E?{@Ur@_@a@rA~AcAr@JsAc@Zc@dCTeD{@bBP}Ak@B@pA_@s@Or
@P}B{@tAMw@u@f@Ii@Cl@dB\[h@qBDMmAYbAg@eBMjAcAfAl@sAm@VDoBj@i@Ei@OMK?Ff@k@`@N[Bw@[lAaAR|@f@WbDUkCc@`Bc@oBsA^OnD}@Od@t@?
h@J`@NNKo@j@Ae@z@gB{BA}@mAYf@e@g@?BgA|@OF|A\aCg@Fb@Un@j@Eq@cBoAx@dAcAE_A}AVnAaAOEgC[zBy@I_B_DgAhCcA}AQn@U]y@`@o@eAoBTF
{@w@z@Sq@r@a@{AFMtAs@uBu@?v@Xc@hB~@nBIn@UKE]SKJ|@gBZwEm@MaA_B_@}KzAe@M?oA}HoBaBwA{De@wBoAwAZuA}@{Kr@qCuA{Dn@gOqDeBTaB{
@cDZ{De@Kn@w@EcA}@eHm@iR`A!CL nuI~kLCLA??A@K!CL `vI`lLi@fG^B?xCi@}@\rB_@OJbA]K^r@c@fBe@qFBe@PV`@Di@a@^{AwA~C~@}Ca@Ux@q
@u@N^{Bb@b@JGSi@]c@_AjE{@b@yAgDBtEiA?SaA[bANgBoAaBl@w@GeB!CL hhDtiTBABBLh@SEGGFUAG!CL z{IzdLACDA?JH@AHFDCDGC?HD@GJHHER
E@EUDo@GDBQ!CL l{IbdL@GD?EQCDCAAPKGKFAABNHEJBKPJLHYAM!CL lxIz`L@EB@DR?VCAEBIO?WFA!CL |wId~K@ABHFHBLCHIAISDS!CL vzIbhLo
@XGxAQ\AkBQrBYt@TwAOCAu@WTh@|HBe@HNFMQeAZx@f@}Be@VAb@[a@A\Eg@VUSAVYOe@d@`@Ii@Nh@RSSq@TiAPFA[TIMO!CL fxIfgL?[M^Hn@o@HI`
@?sE^q@j@j@Gb@SHP\Cl@!CL fwIjvLDEBLINDCBHDOHVKHJ@M@EIKNLXM@FPId@IQCPG]HKIAFm@EHIs@BED`@JD@h@BsABEBJ@G!CL rvI|sLJ@?KOkC
Kt@HRKCEj@BFBK@C?FFC@JQLBNB?DO@TDG!CL xuIbwLBCDb@?LCF@FCBG[Be@!CL hvItzLAOAJGCAJBLIP?l@D?BJJKGMHBOM?MFA?UBJBQCM!CL tqI
zvL?QFMFH?LEVMJCEFU!CL ~pIzbMLQ?FH??HH?ENDHALCCCFGc@CA@JC?CQCPEOBA!CL ~pIjhME@BJEAADAPHT?YFCBGCIBICCADCA!CL vpIt~LHENR
LOGCCIHHFKYEEQFIFNFG?g@L\L]GEHMGEGNDSKMS@DJSIEJPPMBPFg@V?JN?UJFHILFNJE!CL vqIfaMDYPN@_@IFIYUb@UD\c@MWGVKM@PM[EZLJICMVR
XDCIf@ZGAWHKBN@O@LHM!CL fnIjwLM@ALZ`@`@SEt@t@KTw@u@XTm@ES[Tq@@!CL ~lIbjMEMCf@D@FK?NDIMl@FCNg@EGJKGQKN@FGI!CL bqIjdMWCF
g@IRWEIq@K|@_@@Gh@VG@Hk@b@l@Bq@DCTNCSFDZTSIbA^_@Km@LH@YIdCP[JTGcAp@JLi@m@G@s@F]Rf@LQFt@Je@Ug@NS!CL liI|iMFIHFAJE@CEAFA
XDb@KYBOGDACDKACDS!CL flIphMFWAl@MRF^EQm@lAFh@K^JLYPId@MEQb@GO\{@FFFIFk@EKEHBKf@wAQAf@SYKT]DJH_@!CL jhIrlMEQOEGHKUQHDz
@H??QNTDXVK_@q@RTI[TTAQ!CL lfIzqM?U[IINFf@INF@HSL@AUHA!CL lfIdlMEGEHGCIFGXGFAPF@LQNc@DJBQ!CL lfIjnMMg@m@dAFXJu@?LJWCTB
DFGBH@KD@FK!CL |cIppMG@EFT`@HDQq@!CL deItkMHC]b@Oj@CBBMGLCEC@CK\q@XM!CL ldIhrMSQ?HYYDXGB`@P@KRVDEIECM!CL hcIdtMIMKC?BG
EC@?JJJTB?I!CL ~bIdpMECCHEAIHDWDAAIHAH]@J@WLH?FUn@!CL `dIbsMKMa@MWBGPFHHMHA@HLKFFKPRN@MHRJQJDGKJ@OME@!CL jbIbmMFABNSl@
EC?OM@?OIDACVQHBDM!CL j`IznMAIFECEI?QJ@PH?DG@BDC!CL x_IzsMDCHBAHLHGFZCCNHADRQ?IOUGMDGQRBMIDO!CL j`IlrMMKI@CIXMGOUPBOE@
IN@\X`@A_@Xj@Gm@!CL l~HbpMDEHBBBKZMFKW@ED?AFHB@S!CL f_IboMEIEAo@RAHDEL@h@I?C!CL r}H|oMT@SNVp@MBEMCPPJEJOICXKMDu@EIGJEO
QRTs@PDHG!CL j|HlsMFQDLD]@QMEFJKJ?KGFICGJ?DF?ELFADICVHA!CL pzHptM@EDBDRF?GXJODDBGFFLA@FI@BVQICRK]STEMFIECDIA]!CL x|Hno
MKIJMMCKFMh@De@i@X?VIJHVJq@R^LODBBWDBLS!CL nzHjrMMGABECAYBMBB@LD?HPAJ!CL jyHbtMOWAYOAJt@UWHRUTHTMDFRPS@c@VJK`@GO?Vf@JK
s@RXFS[_@!CL bvHvvMKUZEFMMANOWDc@\IZNTNSFVL?DAO[!CL vqHbsMf@FOVE??ZGO@VQO?KEDJYIEHM!CL vrHhwMBOYMJCMI@EGEGF@FMEBLHD?EJ
T@C@HECFNJ@?FDQ!CL hqHbuMJ@AHUF?HPXCDMKFXCHK?IGC[LFOWHDFKMB@M\Q!CL `qHrtM?MG@AJAIG?KVCRJEBGH@JEBEEI!CL ~uH`uMZg@sACYcA
b@n@Tc@Eb@d@AF]Pb@DEK]DIJb@JQU{@]GGTQUHb@qA_@uBP\Pc@LZfABe@H\RIG]JXP]r@P_@f@PRNSUl@n@]e@x@b@g@t@I!CL ~nHhtM?EJ?TH@FGRA
?EMC?OQ!CL znHzuMF?BIH@?NEA?@NT@VAFOABYSa@!CL lnHxuMJ@Pf@GL?UIKD^KN[MDKGi@TD@G!CL dmHrpMAGDSKDEO@AL?NOBHOd@EF!CL rnHrp
MP@BRQlASDUc@RMGKUPi@M`@KNSFPFKRAJMGE!CL zlH|pMDEGWIEWd@FH?ENB?CIKHFJA!CL zlHvtMGGIP[H@o@Pk@d@FNd@[X!CL boHvtMKQQ@ELAI
q@d@g@HDf@FHZIEUVTCe@Rf@BKMa@v@GNKIK!CL dkHluM[SAm@KMAOLCJFDEFH@MPEMv@IFFj@!CL rjHjpMF[KoAF?AQKCO~A@FJOG\NRBG!CL xiH|t
MBABHIi@EJ@FEKMDF^ALDFFCAGFU!CL zdH|mMDQPPDNADAEABCJGAKG@IBCEG!CL x~GxkMBGFAPREHECMXKGFa@!CL h}GdrMFE^JPZA\K@Ae@CEAj@E
IAJOBJm@MPBOCIIA?O!CL d}GzkMBCNEARHDABHB?LGBIGQa@!CL `}GhmMCGATDBADH?@EB@LIIIE@KA!CL x{G|pMBAJDBCLD?TGBOEIY!CL f|GbnMN
K?GCOMCG@KVJNHA!CL x|GrpMIGMDCGM@MGH]FCDDDKBLBOFDBVBEJTIJ!CL ~zGlkMBMHCVDALLMHB@HUZEOGHKCMS!CL d{GxlMCKBAPHG^HTIASMHa@
!CL jzGroMHE@LGTKFC[JI!CL |yGjlMJEBj@EVMFISLO?a@!CL vyGzkMSG]`@Fz@NNJGEYTQA]FMGE!CL zwGdoMOUFa@HOFNELDC@D@x@GAEO!CL |v
G`mMCO^QDHELGFG@HMKDEHCA!CL ~vGhtMFMDBDABVG?MHII@GDC!CL `wGroMDEBNENQJCG?KLEBK!CL |uG`mMJITjAITIIAPKAEYDcA!CL fvGjkM?I
DCD^QP?CM?ECAWNIJD!CL luGbpM?EGDGg@KFCHBJJHEB@RNCBS!CL tuGriMH[SF@]GTM@Fi@OHGQNMLHMUP]TPG`@T[l@rAW\Cg@Ab@]NIQ!CL fsGhn
MNGHK?GMBCWCDAJKNHA?N!CL ~qGvhMDIAGGBQEAFFPJ@BG!CL |pGjnMEQDOGSE?XU?TCFCGAJDHFMDPIDAZIE!CL voGrrMO@@QG?BQNQ@TFPGJ!CL p
mGvoMXeBKc@o@T@w@s@h@Ik@}@`Ak@wAcAf@UOEnBpERtAf@!CL bcIjlMEIBIJCD??BJA@JQLERIFGOJO!CL hyHpsM?OLLLBHJCXOIQ]!CL ~tHfpMBG
MUOJGNLFDGL@!CL,PE llBlqL\`@?ZDDF@p@O^PTRNd@@l@!CM c]ut@x@NBi@a@LKARe@lBYd@uAo@cA~@@?d@lBkAxDX!CM,GA oLarAO@GVFVCl@BJK
t@@RCJDV?tAGTB|@XD!CM,GQ qLweA?hGO`@QB!CM,NG wpA{vAhBWb@AD{@^W?K\LNE`@FLHNOP?FDVj@Zf@Gd@r@l@P@|@f@|ATHLBTDBNCRFLIr@JLj
@PVB@DGLA^N|@DDB@JPHHRANBJAHTENLAJFFd@ATJXAn@`@Z?~@v@BGTQH?@JLL@HTXJBNEPFFBFPRDDL@b@CFy@JGXa@NQh@QFb@FNFAx@YLj@t@?Nr@R
@PNHFRJDDNTLr@v@F@?JLLNAHFROTJ`AFFHj@ZNB!CM,TD _n@w_BUM_@AALGH{@PcA`@_@XGPQJGH?JgAvAMDaAv@MPSKUUYKCs@NaAGYBYIYJw@Ko@[f
@c@b@c@NIPOCa@NUAQFe@BYGU?UO]LSGSLICE@AEGDM?EFBHKJc@AWDADGAWDC@@HIFDBM??HGFBFEDI?IJSAUN?fA!CN syFihWt@p@BnDvE`Li@D{AcD
YnCaEwEcBtALdCnCpC~@xDvCxBBpF`Bb@n@c@n@eAFoDjA}@Xx@pAc@D{BiByA]gBnAeDB_FdBb@QrBhAjF^g@Dn@|@NUhBr@g@`E|Ev@?pAuEbG_C|@L`
E{EO|Du@dAZbBgAx@Il@nAoAFk@Wo@Hw@tEuFxBhFQTAj@@HVHEVRTIm@WM?a@p@AFI@UKZk@wB|AqDfAjCMiBlADa@\h@jAZw@T@IPDBEHDDd@YU~Ad@i
AhAUZx@m@^lAf@WpAl@}@Vl@nBVS~@\k@p@lARS\?Xv@w@m@HhB`@m@Xh@XUGu@Pz@x@d@a@hAh@o@KiA|@p@`Ag@o@bAb@h@b@o@?zAv@[LxAXe@h@Z[z
Aj@hAh@cAdAjAUIGX~@N_@BI\`A^f@rCb@w@@x@x@Bd@fCc@N?~@r@a@m@r@ZzAh@Gu@VhAr@Ux@!CN ykC_hUNd@mBfAW{@BpAb@KBt@~@mArAVsA|@nA
m@^n@e@LdAb@PfA{@\fATk@nA^UA~@p@HAvBdAvB]KSXtBf@hAiAl@p@@fAe@QcBdAoBw@Ex@m@Jr@JPlAg@?k@bAj@HeAt@dAGYb@n@dA!CN _zBytTdB
hBjAIrBbD}@lEuCHwAgCe@HCgF_@F^m@o@M~AaA!CN msCe}U@KB@@FH?@JLA@TUMAHGGG@?GDGAC!CN {nD{tVHC?FB@DNEAMFAIMKDGH@!CN ygEglVJ
CITI?EEELGDCE@K\M!CN kbC{qTK@FTKDDR?I@LDC?FDC@BBCGa@LOOC!CN u~C}kVAGKPG?DLFB@AAEH@BKBRB?AEL@BKIAAOKHEE!CN qzDq{VKFMd@?
ZZI@a@JUOG!CN qdEoxVL[J?FXQv@q@lAI[j@gB!CN,HK _lC}hU?JBB@L!CN,IN w{DgyNKBKf@MJMV?PUr@@LICKDCGGAKJ@RMHGTKHETF^ELGDANQDE
HQDCFO@UTCJd@\G`@[AGJC?SWKRSHe@MOPa@ZCH]DGCYLEq@IK?IN?PETa@C[SEKc@KE@KHE?Eg@c@G@CHc@\CNGMODIIQGEFCbAGV]^KBs@Ac@LQAOa@K
OQ?KJIVUZIv@GNm@PQJWBi@Xc@KGB?HJTMTFTAv@KR?ZIN?ZKNAJ!CN,IN cmDwePGBICEs@IO?GOQNe@FGJ@PGb@FXLVEPW!CN,IN amDu{P?IHIASNE@
QIG@MUc@NKGEDGKCFGEI?QKUOKKHAHMGMSBIS[Ko@IAGDQSOEMY?c@EQBKCOBMQIMAQc@?OQSONIC?IKKAUOMCIPYJCBi@Ji@DCB]EWMEM??EGAD_@IEM@
AKDKGQAe@NGHKGSBEPHBTFF`@EAIQWHQB@BGd@SHABRH?j@f@FMMe@@_@Tq@IULYPU!CN,KG quFekMEi@MEEIYDGJG@q@_@Me@B_@o@kA?]QLQIJ_@A[B
Ia@y@COJINAFIJDRGCQ@YKKEQBSMQ@ELE@EQ]YOGK]EQUQAMQE]DUAi@Fa@C]Kc@Bo@OWUQGMM@GCM]EUIGg@kBIO@USk@A[WQEmAIEUH!CN,KP yhGynX
ODBFBABBIBU`@EBYCEBCZGEC@BTIN@HBEBJl@PHEHHBCBBT@FDATF?FHMT@FCHDAABFDBJH??HBGJHBELP?JHD@LHBAj@Hj@En@Fl@B@TEBGXMHQNIf@\?
HC?@FE@@DKBBDCD@JDDCd@BBENEB?l@AFEACLDD?HCDIOIVG@?EIFGPEBLVDBGJ?HFIDTJHHAXNNC@DEA?DBDf@`@L\BCHFLHDL@EBLCHDLCJNVFG@LCFH
BBNFB?DF@CVDDPl@B@HC?RCFPRBJJDJZ\f@!CN,KZ ufGitNIKe@LKAKHQBc@UIw@ECOb@C@EASq@DUAGGCYFITYMyAl@KJOBMJUEk@F]IIBIYE?Qp@Dp@
KVCDECYo@Cy@IK?QG_@@]_@iCKY@MDETCJ_@Q{@DQN[?KYMa@CIVA\ILg@Oa@W{@OYSoAa@i@]u@E?YZiARmA@_@Gg@Dq@A[JQNDDCGc@e@}@Au@YKESKC
U@UPYC{@Nk@Mk@YIKCm@@c@KWAWG[KGY[K@KIMLG@_@]BWG[Fg@!CN,LA _kCg}REDCRBRHB?DQJCLFJ`@H?HDDLGP?VIFKTORBLEBGF@BHJA`@DF?LSD@
?HHA@LIF@NG?CJJr@MHK?ICGJ[CAD!CN,MM koDg_RKKCMO?]OACJKEK^SCQ@GPQJ?@KJM`@@JMDFJKP?d@QBGGIWEFOCELKCK@Eh@?HG^FPCFIHDREFDL
GNBNEPF\@ZL@GLELLIBFLXE?GPMF@HLGN@Dp@\BF@DKZN@DDRABDLFRXIPBBXHFHZANKB??TTXv@B@[NGBHD?BOLBJCh@f@JQDAa@u@Ok@CMB]ESH_@Mw@
L@Vf@^?FYLANKNNHC@KJEF?HF?IBAVHBa@HE@YFEMUJM@QH?NIBBCTL?PHBHZIT?TVH?^N@CBFHU?UCO@SDQFIEGHSGE@QPEXHTEDI@ODKHHL?RSS]@KJK
A_@IO[YUq@@GJAJGP@!CN,MN irH{cPLCLBDID?HTHBDKHCD_@HOF?LVHGN_ANW?OHML@LGDUJS?UVY@a@KY@e@@EJABIFEBKJE?[CGGC?QVGHOHc@F@NI
HKPABGLBz@o@Lc@NIH@LM\?BIt@\XIJIP?t@x@r@JLSXIFMJ?Ee@Pe@BWGMNQ?eBJc@@s@GiADS?k@JgANc@f@k@BYAW\_@@QJ_@RUPcAEgAVNZ?Jk@`A]
j@[^GbAyAd@GMeDl@gMWmB\oFA{@BWJSb@]R[b@oEn@{BUaDh@?BmAHOAG[e@I_@g@eB{@sD_@yGH{BI_@By@Co@Sc@Oo@A]YeAMGS_@WMs@y@_@uACa@_
@c@Gc@QA]RYh@QPWHINK@e@[UAw@e@Uk@@yA\c@H_@NeABiADYa@y@Ig@MKa@u@SOQEGa@Jo@CoAKaAm@aA?QEOQOOFE?g@]Wa@KGG]KQDiBWEGGIBEc@J
KBG?YQSUiADg@C[DUQYJGEOLMJw@Cc@Fc@MSAQIGED]CAHONSBMHq@rAMEIb@YHS|@i@l@CLAd@ERFpAbApA?F_@p@Mp@F~@Cr@H^X`@EJg@t@k@LUy@y@
?o@m@ECM@}D_C!CN,NP w{DgyN`@ODUMOK?EOi@GFWIEGMJa@AKBSBE?WR@HOJDJC?KDUTk@NO@MH?V]EKDONOGE?ONQH@BACMDERERUNCDWOK?QKWFYAI
HCBIHDNIDIPBFEH[VMFa@FKH?@OHI?WSWFUN@NLZAFu@GMHc@QOLAHENYRGJKJ@DE?OGI]FOQDEJBLEPm@GO]GBKEIDMJA@SJM?SV]@YGM@EHBG_@DGAM@
QSUD[AIDQ!CN,PK y}E{~MSh@EBWAFXDDBl@CD]HCTEJOBIMG?EGMFWCg@VMNOj@BJDB?Ja@HSr@@b@LLIBKJ?LEJDV!CN,RU yqHw`PBWIMI}@
!CN,RU kvHgxU\kAHe@@k@Ry@?Oa@eAIGK[ECCQIGKWGw@?a@EWKQKG[@EGE@Cb@EFKS]I[i@_@Ca@k@QCAEID?IIAKSIBCIGEI?KMUIAMi@_AE_@OKK@M
OWBKTIBQKSESt@Jt@ARGHKCMBUq@[a@m@iAEEAeAG[Aa@IYIq@?e@Mo@HOC{AGy@KSHm@GEBGBD@CIMHQHu@T]EK?MXYFW?]JMAOHMAEEBGCCa@XqAFGCS
NURNEe@JEPUCUDABJHEDPJABGCIJYJ@@ONMJDFWHXDALo@PHFLr@i@DOBBHAJFHYBCHFFADUD@BLHBFKME?MBAPL\C^i@TOFML?ROTNHMPDDCPo@NBRNTG
NBHEBSDGNCN]CWHS@YCM@MEG?q@EGFYF?DHDAAWFWNM@IGSHWEEKA@SFIPCB_@LEDSJ?DOHA\u@BIGe@HSCYp@ZJQNAAYNBNOF?RLHNN?b@o@JER?BEBYK
cAN_@GSDi@EW@YIa@De@EIIAQQM?@[a@w@CYDO?k@]k@Em@IQIaAFOCMLMDUFDN@NPHDLG@@FMLCNQD?JNJ@VVFN@`@PXLDZODDBNPHL@PFHCRDRTRHNOH
LDK@DFAJLAFHHBHNEXJAFJD?NJDFELLBIFDBC@HHBNl@LHXDXEHDNX?Hg@|DEJOJFJNLBPFBFAD@Xb@ARL\AXHDBP^[|Be@DFH@JAXHd@CJDNULAFDL@LL
NAPRVC@NHDCj@HF?ZNb@FDBC?SJMHAFH!CN,TJ ugFasMIKEWMCCMg@t@I?WOKNICCBW@KPi@BQMO@KL?JGHU~@BTCRJF@FHCBD?RKTYNO?MJIGAQICQVM
FMJ[ES@!CN,VN ieC}aT]^CHH`@?NDDCFE?CDHNWN?RORALE@IEG@@PIJANEHHJABWCSDECQDGPQ@_@IAEFGAEk@U?JMJBJIDEPFDFf@SJEL?XHF?NDD[^
CZSBEJOFEPMDFJNHCFFRNVALF@DJ`@CRV@TEF\h@IRO?D\LLd@DBDy@|@DJLFJ?JHGHMHI?INVNJRL?HRHA@FITWLWn@BHIBCHBFLF@DFCXXPDCJDF
!CO }GtkNi@d@[yAaC?k@k@JuBmAG{DiCUpAo@g@uF~@m@}@{Al@kAYeClB!CO cu@pbNrCyB}Bd@qDiEA_A_FSkBgCVkBVz@Vg@uBq@HkDiF}H\}An@Wj
@j@!CO,EC TnuMMb@W`@@VELSX_@R@LIBANINHL@H\AD^GJCPH@A\ILCPGFBXKd@GDk@FALKTSBCDD\CHGBIf@SXGRYZANKDAJ_@`@!CO,PA gl@zeNo@O
AKGESFOAACHKXM@Ec@o@KFYOG[GFWD]PGHa@HALKAKIG?EK!CO,PE TnuMOK?EBMNMNW@KIITKDDFSAIROR[ZKFDHIBGHABHTMH]?EEAPG@CCGF??KRK@K
GIFCFQTOH@JMPCDFL@PQ?IDGCE?IEAHMH?JEJ@TKZPNGBKFCICFMPII[BGEEHCQMHODWFKCSC?AE@MQW?U[UIQJCCIH[RGKGLIH@IS@UQQ@QKA@WRUBOVK
?IGCFSHEAQL?AQNEAKHEGKPGrEfCRo@KU@MPQTER_@TM!CO,VE sF~`LMBKCMHq@Hu@TIFUCILWFMIIBOZi@`@ANQ@EF?JEJ@LFFSCeAmAEIUQIAMRk@RA
PEF}@PSLS@OCO@SPi@K]@a@GKFMC]BMKMWKEWDWC_@[GMK@MJK?EG?FMNGr@P\?`@F\A\BXDJOrAZd@ONFTiDhCALFVMX?JOLBJEJDf@NT?XDFCRI@Bb@G
\?HB??RB?DNEZOTYJU?IHEf@MLQCOBc@EUFSO?KKA_@JSAy@x@uAVEAEFFXg@HXf@?b@eAi@KMm@We@?c@Iq@Eo@_@e@MSS_@OG_@@MeB{@[gBIW!CR kc
AbjO?A!CR kcA|iOXQIFZBIK~BkAVa@bAo@Pk@!CR eq@beOyBt@M|@`Ae@i@xAyAUkBdEmAT}@nBxAuAt@p@cAlB{Ah@sAg@Uv@e@q@!CR,NI kcAbjOX
GRr@OPDLEJ@HGFGCKRMHFNIJMb@Xl@i@vBKP@DVL!CR,NI kcA`jO?C!CR,PA {z@`cOFAAFLDCHOPCNFDLEDPnA?AGR]HEP^F?DF^OX@Zf@LI@K\IL@
!CU k{BltMcAaE{AjD?nCWa@{@\e@lF{BdCHHN_@^SoHhS^lOrAbEhAn@d@_@ZbCGwDq@SCeBgBcCDoDd@m@PdBh@cAX{Bk@Ad@SH{B]@|A_BN{FxDeCLm
Dt@QjBvBKeNa@e@^B!CU cfCbcOu@VKx@\Rf@[F@@VOT^UDa@S_AOA!CU yhCddNR?BHCBF?KHALI?ADD?C?@HOHBOCKDGB[!CU oiCnfNFKC@?GFC?EKE
ELCGC@B@CBBB?A?@CBAHKCAHNADFFI!CU qjCvgNACEDDDK@?JGS@MHILCDK@BK`@!CU ikChiNAIFDE]QLCHDLAl@DACEFCFe@!CV e|AzvCSBGFJXLFN
OBMGOI?!CV {|ArqCTLKd@WL[GOD?Ox@o@!CV u~ApoCZCHJ?DIJMECBMKBK!CV ucBvlCH?LX@JMPOIU@DM?YRG!CV yfBluC@GF??NGV@FTHUHIJGMFM
Dk@!CV egBjnCNACEOCIBQ?EBFLH?@CL@ACDC!CV qhBvzCE@?HDDBLF@FSCSIAEF!CV kiBr{CQQQXZr@ZKAUQY!CW sjAzlLHG@LO`@a@b@S@HSVMH_@
LK!CX d`AssS@AVB@@IB?NGCE@BKGI!CY syE_rE@cA}@b@qAeC`AxDGrCn@HPvB~@]b@gBqAcD!CZ,DE {|Hq{AHHG\MC@NMCKPDNETJHJ[FD?VNf@?LB
LF@BH@t@BFD?JLENHJ?NNL@\J@DHGX@NFH?b@X`@RFMLEAAJGDALFEFDJSJ?NMJg@HADKLF?BH@FLFGDOH?BINE@GNCFQJI@OCCHW`@c@DWHMJEDK@CEGB
QJEBORS!CZ,PL {|Hq{A?a@SCEFEGFUEEDEDSH@HEBIHCCOLo@AUJK?WFEFBIUDQGIBSLS@FF?DF?JFNF@HKAOHEBMPSLEHQ?GSWC[C?@IKBGJQJCCH{@F
CDY?BHCAIDEEI@_@IOBCF@DEHL@PHGBS@@HGJOEe@IDDQDAF_@FECODUAOHA@CHBPIFU?K^G!CZ,SK mtHutBDRCPBRFDHVH?Nl@JF\FF`@ND@NJLHd@EP
BNGT?PTZ\N!DE ykI}k@Ic@]dAm@y@EoCz@c@g@KLw@HJXAiB]B{Bt@{@Js@y@tAKZAv@GJkAGCfAa@qAmAdA!DE quI_z@DeBz@TA{@`@?MgEbAlAP[[u
FO@}@sAJmA@z@HPCPVL_@cCpCuF!DE cpIywAm@nABJHKNFIc@JSL?K\REHPEgA!DE osIkeALIAf@E@?LCBGCEQJ[!DE }rIstAHMJHCLEK@PEM@d@JZH
IUx@I]GTIUKXB_@MMLBGELYOA@NILHVOGAJG_@@KFLHGBq@RPNW!DE,DK cvIcu@?o@Hy@HIAg@!DE,FR khHmn@E?MLE@CEI@KEG?QKOFOAWSKAEIM@QG
CES?S]GAIW]UMt@Az@GTIHCACL@JHNEd@DFABK@ER?NJ@APADG??BKFKNECKLIT@H!DE,LU ctHuf@U?MMCBISQ?Ef@KN_@VMC!DE,NL e|Hmd@GBAEGAA
IK?CJG??XMB@QGGOa@ABCE@RG?YYWCIBQRGAGPG?ALICGDE]@OILAGDYHOAGE?@OIa@?QKQGDITIOAOWg@IBQGONBLEd@OFCMCFG?AG?w@CCa@Cc@Y[BUC
!DE,PL {|Hq{Ag@]i@KKJW@On@OEI@KNIBEFGAMQOAQKGLWCIXQDG@OQCBKEUh@IHUr@IGKBQg@OIK@KKEF_@FMJe@F!DE,PL cpIywADDDC!DJ yfAgmG
WP@x@Xr@SP?_@_@U{@{B{ALk@h@!DJ,ER }lA{gGII?I^g@MUQ?UO@EQk@!DJ,ET }lA{gG~BvAX\^Fv@Gd@?LDLc@CSGKCy@IQE[BULGBSCI!DJ,SO wc
AgkGaB_A!DK cvIcu@m@CDj@Gm@{@LUfBwAENs@Uv@aCMd@mBaAaAn@?Fu@qAXWoCTvFr@t@?c@RDU|@U?}@iAI}CsBsFrCv@OfADJNkAr@E?d@NbAKgBN
AJXPDD{Cx@j@G~AfANC|@\[CxAPy@ZdAn@i@h@v@ZaAP~@!DK _uI}hAIC[f@RJ]fAFf@POFT^}AEcAKC!DK }vIslADWFA?f@LZCPOK?UE?GFDa@!DK s
vIq}@RIBTEN@WGh@KBDQMH?XEEALC_@Rk@!DK _wIybAOIEKnAj@@HSPIWCFCCU]!DK qwIu}Ac@lAh@NTmA[O!DK cwIkaAK_@a@I]X?\Ie@WTVBHZQIQ
h@V|BJYETbAy@KSHMHNDkB!DK e|I_aAGCGJICJGBIF@@CAEDFLBBDEJG@GI!DK avIgjAHYt@j@iAn@Ga@Ur@Ke@IlB_@`@GWc@JQj@@_@Oh@Y}BYn@Dc
Bd@^Va@u@]d@WNZ@]OGi@LE^_@kAPiA`ABj@nAf@u@VzAJa@Tv@T[!DK qaJav@OMMF@KUELVB^JD?IFVHF?OJMI]!DK ieJsdA?GDC@XFCHJKb@GSEe@
!DM _~Ap~JQUc@?UHI^PBbAW!DO ezBn_Mm@wCr@qEjAc@AyBj@xAXmDbAqApA`As@lFt@jCm@\XjAjCbAwAfA!DO,HT ezBn_Mz@KHDDHNKFOJ?\ZFP@A
AKNMTAJBPRB`@VUH@Vg@TJ^@!DZ izEzLG{AwC_GRoAsAsAaAiEkAwNBwDr@eByA_Ff@iBg@u@n@iCQiC!DZ,EH {kDfu@hA?!DZ,LY _rCyiA{CtAs@fD
Px@Y`@]HO\E@}ABgD|Bc@Sa@iAYIIB[EONiATYGQKKDIMi@MwA\gBMcAB_B^e@V_Ar@Um@!DZ,MA izEzLPELa@JGXi@ZRTW@ITTNKh@Ob@HZCJHJQPGDA
\LXAb@a@P?FJd@[p@mALPDRDB^FDDB?AO@EJ@GdGHfADJr@UVfCANDLr@@?NHLVAHDDEGOPUXMVTXANb@F`ANh@XTRZRr@f@z@PPhAt@BRCNQFDn@?t@Jt
ALNKb@?d@FTPP?z@v@lAb@`ANJXn@pE@!DZ,ML g{Cb]jWid@REr@D@]LKJg@NOVCRW@OJECMFUKQ?GPWVOFUNwAVq@DCn@B^KJLd@PZc@BO_@mD
!DZ,MR qiDfu@hMcW!DZ,NE _rCyiApO`[zGpI|@vH!DZ,TN }{Doz@oJ|A{AnC}@Hq@d@CPMXI\k@Di@Zg@Lo@GSUG[a@KWs@W]EDMK]Ba@Ia@YITGDM?
[IUBSJOBwBWGJCXG?Ys@MEGHA?Km@SF!EC dTbuNi@oAkFa@jBXF^q@InAp@qA`C]Ro@w@kDd@qA{Bw@f@}AyAqCD{@yE}@_@!EC rOjsNL]LPj@X?Zc@A
WIK]!EC hCdmPAIN@LRPHFVEPk@k@CS!EC jBtrPZ@RZSf@UAKMEg@JM!EC zAhzP]AIJBh@b@KDSES!EC v@`uPPDEj@MHUGAIH]NK!EC pCpvPn@VDdB
e@Dm@kA{@v@q@HCb@WSEc@hA]d@i@^D\c@!EC,PE dTbuNFMJ?BEL@HEV@ZKHPNLGRDJLBXGAWf@ZDAHSQWQICMT_@@ONMGa@P]PBd@O\]Bg@DGIIQEEOQ
DKE[m@UEGDM@m@SWCEKSCKKS@AEQ?g@IBQREEMI?MFiAaAyAwFqAkBuBgB{B_@HKAWi@LOAIEO?S\e@LMR?FIBCC@OFUCSEI!EE wrJcnDe@zNb@LOxBfA
hGb@JHk@j@f@GeADQLhAfAo@@aDzAn@!EE slJepCFSC`@p@vAFrAt@p@KPa@o@[fAKa@_@b@Ps@WSQgAXgC!EE cmJcqCBCDF?XM`@O[DYLI!EE }oJ_q
CBED@@NAN@JIHEKBe@!EE aoJ}iC@]^ODSYk@FMIEA_@[TU`AVZDrAHe@!EE,LV qfJ}iDCr@KTCTJL@XFN?PGLGXSXM\M@Cj@KJ@XIJMj@GFBDFEBH?DM
DANPt@APFH?\P\AL!EE,RU qfJ}iDIBCIOAEWK@CICDAc@GSEDETICEHQ?YXS@OKeAZYMUm@a@YWGGk@AREc@AAMPGN!EG iwDayE~I~BgDjE_H`CpAn@j
EiBfCgCxFmAlLoFvBaCC|@zC[!EG ubEwtEt@dHWg@R`Ai@t@EVp@Rm@bAq@WZSPi@k@r@CLR|@a@zAj@hAAd@e@uANxBt@LQj@bBnEmBtIw@pL!EG ufC
wpEG}@!EG ohCoeFMCy@zAw@h@WjAa@\i@N!EG,IL abEauEnBm@VCHGL@LM`AYfB_@!EG,LY {dEe|CNPPFT^D@|@Ep@Ux@N`@Z\NJAl@UP@^MZ@h@STC
zk@?!EG,PS abEauESH!EG,SD ohCc{C@ef@g@UGKJM`@H?{Ix@kA!EG,SD }fCurECYm@O?oP!EH {dChiBnBPPG!EH,MA {dChiBIw@EiC@y@Fy@@aBA
YIQSO]KUByAqAyAIcAM}@Ow@YSWe@{AsAq@MMi@gA]g@w@WoDq@GEM}@UGs@a@_@a@UCIFQDY}AA_@Di@X{@Ik@JY?OAQm@_A?qAEi@EGG?WH]Eg@H?[
!EH,MR qiDfu@`G@@xSxN?Z`AHt@p@nAf@XX?d@KhFM?rWtAVXC!ER ooBgpFdQ_FqA_@fBw@bAiEjCeBhAyBdAQdBsC!ER w`Bm{FL?GpAQFFE?UOL?NI
?BKI@CKIPF[LAEG`@C@MEEEFAIJW!ER,ET cxAicFEGGc@Dg@FICK[KEKAURSJAFIJEBGHABCyCcA^WFU?U^ORWMwAOUOEHW^O?CIGCc@KMLY?]LQGg@DS
FQX[Na@Fc@FKn@i@p@]hAgBPMv@a@\m@r@g@!ER,SD cxAicFmDRWQ[KKIO@e@IWQcAYSK[BQHYAMMYGUDIEKDAEHYGc@DQ[Q[AMk@OGCGFSU[@EJAAEKA
AGDMMEKOGEe@QU[!ES o_Fv`@?EBKAEB@DH@?!ES y{ElQFE@A!ES ehG{RrBDrBxEl@tElFvEhBh@rBiBnArCvBdAV]r@~D|B~A@`MrBzD!ES enGdJ@x
Ow@pGb@lFy@lDf@nAr@SE|Bx@vAx@c@Mi@z@V_@w@j@h@Dw@~@n@\]!ES {`Fn`@Xp@c@tAkBnAg@q@Vf@gAbBYGXNC~A!ES amD`oBFI`@ROb@G@?UQY
!ES enDd_Bb@AVf@M^WNq@UFq@II\C!ES ioDdkB?SJQHCLN@NONUE!ES ynDveBq@Oe@o@?f@\d@LpAdAm@C[UU!ES srDhvA?UJGt@B`@PLr@V\C`@]y
@gBq@!ES _sD~mBGBCXNP~@_@_@QKBMIIF!ES wuDfsADKh@JPl@LJCRe@MQs@SK!ES gsF_IGNF^HLJABNJ?Jc@KA[i@IB!ES swF}SDWPBlAlAUt@c@T
Pd@UZy@{ASiAJNBURL@i@!ES qxF{YJGCFL??HWt@?\GCGHK}@JEGEXY!ES,FR ehG{R?PGJ?RJZ?RFHDCATBFIPIZ@ZJN@HCHMDKj@!ES,FR giG}GUP?
d@KJA`@Mf@@JRDFGBD?l@GJHLGFCLFh@ENOF@NINHRCTD@@DONEPMB?b@Kh@IZCDEEBJJBCPEDKKSEG^DJID@RIHIA!ES,FR ghGkK?CGFD@@E!ES,GI {
`Fj`@?B!ES,MA o_Fv`@LK!ES,MA y{ElQF@@I!ES,PT mgFhm@y@JOJGCGGQEWYYGCUGGBSc@MD\SLc@d@a@QGBOCWi@G@USQHAZK@GPKAMNWCEPSVQFA
kBUCKMK?QIQNCJKBICG[QQOLMIMFMGUDO?CC_@VGE?USGUUC]UWAKQGMMKJERCPBNOFYKAJKACFB@@TIPFDEZDJIRDHJ?BBF`@DHGDAHDD?JA@EAETFb@I
@FD@HFJ@XG?CFE@[YEF?JOBHXHv@HFDN!ET,KE {WydGDHIZDJAHD^@t@KPQJKTYZ^jAD@Hf@`@~@b@Pd@d@PD@FKJAXCABRK\B`@Ib@KJD?CTGFHJAdAG
JOJmBpDI@GJKb@A~CMRUB!ET,SD az@}sEm@EeAWOOUEeAHi@[S]Zc@J?II?Ga@WIHo@MKF{@Yc@DQEO]MEIMYEIKMC}@e@CIKCKcABQYCSDIGI@aAQo@_
@OA[K]Dy@S!ET,SO wcAgkGNDHLHBJJRFDHTILMn@MV[`@QFWl@KTWXILY?M`AgAhEwQ?gEjHvH|HfHG`ETvAd@pAX^^JJLRhB@f@Vb@PD!ET,SS az@}s
EbDGLBXZ@XHN?FQN@LCLFVEVJLF@L?FIFFLCFLRPNFLEHGBa@HK@MESJQ?QDOJGJWXY^CPSAITCNOH_@FKZC@SJO`AYRAd@Wf@A^UNCT_@DAFBLGBIOQ?G
JYAOJWLBTENHh@@PEZ[!FI myJylDNhGc@c@t@~@UrA\e@Kt@\Qx@rNUWl@z@DbAUcAQO[zAi@i@^lBg@Qc@pF_BTgAu@M\G{@{A~Aw@YaAz@wAiA@q@c@
d@MeDq@HcBgG{C{D[sDa@l@mAUY~Bu@EPlB!FI owJwmCIWRXNCJVBEDDENHHM@HVQ?CHEc@Ab@ME?EF@KiA!FI axJkhCACAFAGA@ER?KCBIVD@DI@JD?
DU@??O!FI ejK{dCEB?FBLD?ANC@GGA^HCDI@BBCAGFIAK?CCDEM@ME@!FI suKe{CBM?n@FRBE@OBRADGBDHMLGQAc@?ID??U!FI,NO mnL}sDKVUCc@k
AOUg@d@[tCKBEh@e@z@Br@FHHl@BCBFDh@Gn@@`Ah@`ADd@FHJGLTBCFBFHHGJPPHNENBHIB?V`@Af@Ll@HHTBFb@HFUp@G`AUnABZNJDp@Lv@KX?j@Iv@
B^UFGPSVIZs@jAC`AHh@JLPYHPK`AJV!FI,RU myJylDkAeCEY[e@]oAQWM[MKEWO[MKM[{AeCUw@KI[s@y@g@WYOPUj@UJOl@Q\QfAu@~AIk@UYWk@KGO
JKESn@Gl@GJMGENMFMm@G@GJIAEbAU\OFGAIMA]EECFEEG@Ep@Q[_@AMUMZI{@BSIAUD]V[Jc@p@QNUHOTUP_@l@MFOI}@sAi@oAKGQCEEYfAq@~@SvBEL
aAh@g@u@UOEL?x@EDYkB!FI,SE onL{_CJy@DCBFFCB_@H]JQ@SJILs@DCBc@P]?m@HgAFQ?KHQHa@LQRAE[RMRw@FBH^V?\MFN@AHHHIAUDc@LB@GHHDZ
D@BCFFBAHQNIXi@NMBJFHd@@Rl@B@NGFBTKHa@TYREXU!FJ ~hB~cb@a@?SOAKPGPHRX!FJ `dB_db@HtAd@`@J~A`@VAt@^FB]f@Q_@c@LWm@o@FONHGy
BUJg@Q|@lAMLiBgB!FJ nuBeza@@KFAF^G@?HLTDEHBGBFLEZMS@OUS@KIIFQ!FJ noB}{a@iAV_@bAa@Jh@dCvAt@^Q^mBu@cD!FK tcIb|JCSEA?F[IB
FFADJBNKQEHJ^RU@K!FK nbIzsJeAyAE`DLJBQB^[bBbAqBCjBVMOi@H_@R^OR\`@Ai@NXHdBVo@KUXSYGHc@a@UEiAg@m@!FK f`InwJ@WMMGB?ZGN@@D
EJ_@@HEFDPDI!FK `bIjhJf@vBQfB`@}@Z@W|Bj@k@MpAf@Wm@jAoAeBPk@]?Ob@A_@]PIo@UPLkBTOJd@^y@m@JGkA^Y?hA\aA!FK n_IttJ@]HQCSG@C
FDHED?TCNBFBC!FM kj@i|]@EHC@FJABLAJQBCDE?GI@SDA!FO u~Jvh@CEIDBLEDCUKZ?QC?ET?NCGAFCCBLRQD?Te@!FO iaKlh@CAGHGn@LGBWLQCEG
?!FO ecKhm@FY?RFa@G@FE@@CMAD?C?MGECPIPDTCRFC!FO scKdl@BSD?BUV_@H_@QBCXCMED?PGIG\ULCXLAJF!FO kdKbk@TSPk@IAGN@KVSE@EMEN@
UG^CUE`@EGANCA@RF?IBCIEHB\BC!FO ycK`h@FKKDFO?G?AG@CN@KCIGPMJBDNCB??DFA!FR i~HwNj@zDfCQbC|HNaARpHeAZCfCvEsBKtBd@De@bAd@
fAgAlBdApH`@@O_BP^Ds@@`AID`@@Ju@NvAl@gAByE|@]_@sANf@HmBh@b@CiBDSNc@KtAxAGfBiErBW@r@l@yA~A}@qBvBzD`@]QTYTj@bEj@d@|@
!FR upG{m@?@@@B??BBB!FR gpGam@hCrF}@~E[g@Of@j@`@ORSBKH^ILOe@lDtAfDfCM!FR yfGqt@iA[QsBaAK@UfDSzCbAe@tAYYKr@_@]@f@_@Y]`@
!FR c~GrFKDI\LC`@a@QEGF!FR,IT a~G{j@LLD\HBNGJ[H@NERc@PLJCHHCDBLNVERJZJIDMREHS?ODMF?TK?RDDBCRTJCDKDFH@TSFa@Pg@K_AFBLIf@
h@NC!FR,LU ctHuf@G^?HHJ@VGDCPGH!FR,MC kpGom@CDFF!GA rWmdAkHxGd@w@Kc@GBc@jB}A`AHq@Qr@s@Fs@f@QFLG`@[LSZCMw@Gt@QFOOWAB|@m
C`Av@}@uFcAr@[QkBeAnC[m@h@MeBFCm@!GA,GQ qLweAhFC?dG?HJ@BDOZ!GB ewIhl@[eFrAqAb@j@McAd@[\Pa@FMZz@Wn@zAKl@!GB oaIxOa@}@rB
~B?pFfCxBzAlDPgBcBeEn@kB{Ag@\iEu@aFW\d@gCe@aJ{A}AMtEmAsDe@VIsAmBa@{@~AFzFs@eAu@Zw@|DXkDyAdAQ[gB~E_EtA_AdB]bBTvAKrBSb@a
@{Fc@z@RdA@JCDk@aDkEgCUzHj@fDe@o@TrAw@aCFr@Et@KNFkAyCeEd@fHc@`Bv@b@Xo@GzAT]Lh@HCLm@XY?rCx@{@G`Al@EMgAVv@Cy@^n@Hw@jAdDD
iCJ|AZcA_AmBRV?o@lApBlAZPs@jB`AIq@sAi@q@Vq@gBv@rAXgA{@KG_@ZTNCJiA@pArAu@zBjBp@{@o@?d@_Bm@BZmAm@wABmB|AxBxA_Be@eAhCz@h@
oAXfHtArB[gC`AHHc@hCnG`@YUgAVz@Nc@e@qBT{@Vj@KyAj@{@g@iD!GB elIrX@KVb@Hd@IC?TSLU?Eq@VWAS!GB }{HvEBCFRH@BTQh@@NUq@Jo@
!GB {yIx^GFEGYTCRLP`@GBIBc@CGG@!GB m{Il^DAKRYNAEFQLKFABB!GB g{Itd@k@TL^H@MBFV`@HSa@?OJNJQDNHEOm@KE!GB u}Ifc@GODE~@t@AR
UBKe@ATWg@!GB u_Jpb@DEANFF@OFTGJRnAKR@WMm@?b@Wc@DTOh@CIGFGc@@QTSN}@BF!GB scJpf@DOBB?EJF@JKVKY!GB ieJfl@BGLJ?PBOJA@PFY@
X[TMMOFCOLYG`@BCDY!GB igJpk@BKBDEL@HFM?GBBBb@?a@FB?\EFAEGj@MK?Q@B@AIQDB@MABESD@@K!GB keJbh@OITi@?^Tg@FFG_@LMSIFe@LZPBm
@gAIbBCIKPg@GU^HTd@U]`ATO?LJCMTHJVg@!GB ygJpj@Sm@MHBYWRKM?SJVLI@WKOGNCe@MJD`@AFIq@MDAo@Ch@Ug@]Hh@vBRU?^NAUHFf@ZIAYJb@H
u@Rx@T_@!GB mnJhSCWBD@ZQNAHIODSNODN!GB qoJ`PFCHTO^Fj@WDPJMNUIC[Ne@LX@cAFJBIGK!GB sxJzEEMLRBK@RDQDJBIDXPSFPHIJP\BKTi@WK
HMGHJGDCHHKHTELEKCDBVML@k@IIFKKCAOEZSH@^OOHM?OERSc@\F?GPLS]LMBLAW!GB izJfEGAARDBPAEFDFTE@YIBEEGJ?KGHBMI@!GB gzJxDAUEDC
ICBGKADCECJHD@FEEEBHJDABBBA?DF?@G!GB,IE ewIhl@DTFHZHLNH??TDVCNDNLO@[B?Lb@ATHLDRPU@KJI@MNC@_@JQ@UCQDC@OGBCEF??CGEE?CSE?
GJGCOa@L[HC@BNQBICIDIRDDGCq@IE@O!GD ikA``K`@BFJAREGYCMKDK!GE enG}xFLm@b@WNgBr@y@P}@~C}@nAp@!GE,RU ydGeaHGHAPIL?VEF?TOL
Sp@C@q@WKV?z@[ZEJ@PM`@\PUPE`@H\?PLL@ZLVId@CDEAMOE@EZOZOfAS^K?M`@?^DHQf@AL@^H\EVAbAM`@GD?RIX?ZOZOj@DXMx@D^^N!GE,TR }_Go
nGI?EJB\MJALIOOb@WXDFEJGGEAAB?h@PHJNMz@@ZCLPZGRE@@JEV!GF m`@pqImAm@z@aEdBiCh@J_@Ud@i@fADaA[HUpBW!GF,SR qMjtICG@IOGCMGG
g@Qa@WEBOESDKAADaAi@_@AAJ_@NCJm@^UAGLOCi@JOE]BIF[@GGO?i@[W[!GG itHbOEK@CNF?XCCA?EM!GH e_@vPDPD?@D?@EB?D?R!GH y^nRbAcFi
E{LEmC}@o@!GH,TG qdA`@FIAQFIp@HHHX@HWPSRICQTG?KBEJFR@LIB@?FPCFDZBRE@DGFDBHC?MBEBDAVH?BMFLF?@GCIGAAOBMF?DIR?FFLAHFTD^ON
F?HD@EBBB^MVc@d@QRZHCDBrAG?DPBBHP@PCDICINE^HX?DBDPJKLDPKBIT?DGBKJBLGT[@QRIJK@QHA!GI {`Fj`@B?@?A@C@!GL {uKn~F\t@tB}CPpF
^iE^v@p@}@_@~DNZr@oDDdDJk@Vo@_@zCbA}ABzCTuB^XNvGhAeEY`Dh@mCfAx@KuAPz@Hm@T\KtAHRJ{B\d@G~BLmBXUJdDn@{BEbELsDVxCZgCGpC\{C
j@~Aq@zA^MOpBd@mDZt@Ok@Ae@Bb@Zs@Bl@Vo@MvE[c@OTnA`BSrBUqAiAy@vAjCyBkBz@rBk@]`@vAo@kAh@vCmA{B^|Dm@kCi@}@K|@l@TJ`@Hn@EFg@
yAOp@U_@hBdFa@`@\nFe@kBBlCIoB]M?xA[}@f@bBUl@Ko@OKCpC]gDBp@OYH|DOmCQnBs@iA`@`Cs@uBYd@d@ZD|Ae@eABlAUmABvBs@tAmAyAHhAi@kB
R~ATPJVm@o@OzAYmBPhDUYO~@McDGzDm@oCXvDk@TK_AWy@VjB]SGz@e@aIBbBc@e@v@vEU`As@}H]rCUwAj@aA\oBmA|BYk@PnBo@ZWZO]Ax@zAcA?xBx
ApAHbByAE}@qDj@zDc@a@Wr@k@u@?pBu@iDEb@Oi@McCPy@Ee@MlA@bBRlBv@bBw@CV`AYq@Fj@a@OZXOvAc@oH]ARzIkDuL[_GHhFdDfMGh@]kBFdBs@A
GoFQnEg@uFo@xIy@aJp@iEMeDFdDg@bAOqAP~KThCm@c@w@iFAr@CkAXmBGeBd@cCBaBYdCSyDArGA_AWsCI|EQaAHhBTo@VhAW~B_@qCb@pFr@tDc@e@Q
\a@_DMx@TuB@kAI]a@vGG]VaL^aCGsAq@`G@_BMrAEk@W@QoAAN`A~H]zDy@yNWXQcAN~Bc@aAFl@o@U`@kDa@|AImBE`AYSXtCq@q@KeC@fCS}AUlAGyB
a@nAUeAA~KwBlMUoJ`AwFLkEG\[]VzA]fAOkCO~CAcDYj@]|EJuCKy@UfGo@wBd@vD}@oFLdIc@qFYWVdBSzEYiAa@k@l@fCs@Fy@xAE{@?~@f@E|@wAZj
Cr@e@?~Hm@lAm@qEWy@e@c@x@pDKbAkAyDO`EEoGGnCs@_BAlAG_Aa@b@MvD{@yBw@bEM{AeA~Ci@y@b@lFy@kFKdCGcCq@jEMgAUr@YvEUk@]fBQe@HxA
QaBo@jAGc@cC~]n@bCi@nA~@vDMjB[cAGd@VxHp@cDa@bK{@pF{@iIWdLi@oBj@bEm@jDk@iIVaTOe@MhQB}Pa@tAMyBm@xBj@rIa@hA\WLxBYtEUyCMAN
hF_@mCLjGmA|IYwBElAg@s@{Bw^FuGGaAmA_EaBh@Y{FPlSs@vAeD}VlAoDoAtBFiMIe@g@rAWkBs@fC_@wDHqIb@_@bAkLkBdKWbE_@gZW`BQgFp@oDhB
p@JYBi@Eb@aAoCa@DtA_RG}@w@bH?eIk@bFgAhBJcLjCeZQaB_@vCUiBOlASm@LcMmBtT@gVv@wAq@x@C_AdAkJw@\IpAUhb@WvDFaUg@nLGUJ_OSdFOiG
hBiXO[]dCa@eMKfJk@d@a@kr@z@g^Zto@V_EXrRB_AZ`@kAq`@Go]`@}Aj@dF[iK^RZ}ObA`OJ`o@VmI|@bQg@er@h@Pp@pKRaAy@uQ{@g@KiJ`@aAlAf@
zDfO_F}XPqCn@~AGmMcAcCQoFfAmWzAhKDnFRsAn@`GMjJ^vEUdFTrGZy^f@hCVfVBg@n@xAXqFhBlAi@_A^oAf@fEd@?JxE\n@FgAtD~EBgBTTsA{Bx@i
JJ]RdK`AkIQqCb@w@fAp@i@nKJrFH}Dd@fDi@rB^jBTyDFv@NmAB~C@uDf@JRkK\lMr@mOHr@t@u@t@p@iBtOh@iDOzEnAmKBbCXrBQ`@QdBBEd@_CUyEb
AMJdBCwIh@uAn@bCgAhNb@}@TjCBoAh@rANcBdA_@oAI`@kHtAr@GfEn@xCyAvI\qGO_Be@vJv@nAsAtFvAiEv@`Gs@nGr@yDThGBaAb@Nu@oEVuGz@lEQ
jCBxBVwE\^m@qFr@cCXdGD{Bt@j@{@_EfByKt@zBUuFd@zBx@Eq@oC^RBq@JdA\o@JxBC}BTx@@sA\fAt@yAPrDqARpA\@nCq@nCeCpBw@~IPlA{AbFWhC
pAaG\fFNwOh@mAbAxGg@vEd@y@EzCT_B|@lATvDLeQx@dMX_F{@uB]yHbAuRh@~EPw@@xDXeADxC`@s@\zETg@NdCVi@x@nDv@vPf@h@k@|A^xA\o@]vCd
@oAAfFY`@Gg@AvAgAbBtAsAIhAD@HoAl@An@fFJ[N|@\SD`AVm@Dz@ZYPvAj@Id@bAa@\pAz@S|E`Ao@f@rCc@D@d@n@zAk@Lx@RWdCuAgCWfCLx@RyAD|
@z@?O~Ah@iA^TE`H`@lBRuAH^Te@NfALc@?zD!GL yuJhtGKEAEDDDCMWOPCXZL?GMMRHB?AK!GL kxJdyGBAPFJZBPg@KDSEG@K!GL }zJ`bHMc@@OK]E
JACb@`CBQGS?Q!GL arKr|HK@Ad@VLFPBGFLFI?PB@BGAPBDDOES]_@Qc@!GL kqKv_IO[IAKO@`@NPDAJb@@g@!GL kuJdpGHMCHHRMC?BRTCDQANP@PC
BICS[Nq@!GL wuJlrGIMCf@Vf@DSCUOENAKO!GL mvJxlGFEFNMZCj@FSVTONHHIf@Kg@@j@Qd@GKTsD!GL wzJfiH?MNp@EECBDb@EJCE?LILGu@FMA[D
F@EBJAU!GL igKveGDc@@dA?c@DBBACj@E@FVGFCE?HKSFgA?H!GL ojKd`GJI?JMNLCKVF@@Jo@xAEc@Rq@HB?e@LU!GL kpKd}FAIDD?hAEFKQC[@]FD
@CBF@K!GL _rK~yFS~@I?@SQ`@EUMPCESj@D\b@u@b@WH@Jy@IG!GL kyKziI?OFANd@CXGJEIEo@!GL myK~eFACIZFZFM?M@ABHDWE@ESCH!GL gzKbi
FFe@]rATr@RFTOBa@EUINHUOy@Gd@AOMF!GL }zKtdFGW?YFBBPLCBD?VGKML!GL kiLtxD@CDDF\EVGBE[B_@!GL yjLzjI@YGNCKN[HR@ZGVEBCY
!GL _lLvcI@]?P@BBCFh@ERDf@E@ECEk@B]DNBGKU!GL clLhfIDGOg@AfBHf@?OBJ@f@LPQuC!GL }sLb_I@sAJ[Tz@`@AHj@g@h@c@kAFfAKc@?F
!GL mpLxiIy@yEoB|GWrEl@bB`@yBHlCd@kBCvBn@iFUs@Ci@Tl@Fc@FlDXuAOuD!GL yvLzuIAi@O\El@PGDY!GL kzLzbIJq@DRAtAEJKCEOFo@!GL k
{LfpIJyASYc@l@\bAL@!GL k|LfgIGe@INGnBJh@VKJ_@C{@Q[!GL e~LxlIBq@YoA?nCTM!GL o`M`{IAYF]L\AZITGW!GL _cM`wIBCAJZx@BTGd@GGG
i@Ed@@g@QqAJF!GL keM~{I?UKGCI@`A?DDEDr@FI@W?_@GFCGBK!GL {dMz{IEa@Fa@BTDIKUDKSQW}@Gl@@DDWHbBLDB\HD!GL ogMpzIAQHgAFQFl@O
JHZId@GO!GL yjMd}I?ODIHw@J]@VBBBCC^CSCAAJEGBPGZA@AEAD?PEXAQ!GL klM~}I@_@CIQdCF\?UBEBJBEC_ADBBGE_@!GL qpMpaJCs@In@JhDDg
AC}A!GL u}MjqL@EHh@GdACICsABK!GL ubNj~L@o@JfA?tACEM~AIeALaC!GL {bNvvLB{@BjEMj@CoAHkB!GL u`OjlId@uF?wD_A~HBxATR!GL abOh
uGHSZ~BVcAF|@qB|OI}Gt@eJ!GL mdO`mH@_DEQQhDDVJABM!GL mfOnuFB]PjAOhCOd@H}E!GL cfOryFNo@IfD[|C?}BPiABmA!GL yfOtqFHe@c@tKG
u@CZAIf@kI!GL {rLnqC?[@GJGBJAf@KTC]!GL axLxbDFK@O@FBADP?REPACCBCM@OCFCK!GL eyLjlD@MKs@Qa@?~ADFTC!GL eyLf}Ch@fCNjLsAeEi
@aHbAkA!GL ucMdhCA`D`@mCZ\?~@_ArHkAtAAmGpAmF!GL wfM~yC@EFTJADDMrA?UGOEaA!GL seM`hCFnCc@dBM|GYmGZ}FFOPz@Ls@!GL qgMnxCK{
HIQ]fLNgJg@xFBzCj@|AZeF!GL aoMd~BJk@RbF_@nCi@sCHoC^c@!GL mqMbtBJ?BN?dAACELQ_AD]DJAM!GL }qMxqB?MBNHK@^STBk@!GL asMxzBBO
`@pAWjBQYQHIs@HkARj@@iA!GL ktMrkBGKH`B[h@@d@QqAUp@Vt@Oj@HpALUr@HGiERs@Qs@MB!GL gzM|rBcA^w@GSv@DVTQDk@@bAT@`B}AN@GSS?
!GL gdN|pBCsA]e@MN@d@RRTv@BG!GL ueNtdCBKEQIOC@ACCKDn@FLFA!GL weNvwBHODL_@jFGaBTq@@uA!GL ofNxvBKKGb@GDDa@Ey@HLHGTj@?PME
!GL igNt~BCOE?MVNbAFkA!GL wgNzxBA]AFQNIZ@FP?D]B@@A!GL giNfuBRAD\Ra@Bb@Gf@WHCEUeAFC!GL gjN`qBCCC^Nr@D[Ms@!GL ekN|pB@CF?
Mi@ILAPFNFA!GL {jNvvBI[Cr@Ao@A`@Oe@E\CWAR^zAJi@@o@!GL _mNnmBAm@MGMn@Xt@HFFK@J?YO]!GL yrNftBWkEP_B|@tD_@vFOaBONFo@!GL c
sNzyBA[ScDO`CHn@RTFG!GL c}NfnBB{A]xAD`BR_B!GL m_OnyB^mB@sAy@pCBz@RK!GL wvNl`LCg@Ij@?`@HMBW!GM upAtgBu@N_@]x@s@U_@JE@CE
K]@AcDCGGAHhDTp@CXm@F!GM,SN upAtgBQG?G?gDa@AEk@EOD[CSIIUEIKXe@F_@JKBMAMTk@@a@IOEk@EIQEUNGPXjAMRWLCPFTEJQDGHGf@Nd@GD@PJ
NXHAnE!GN ow@brA][kA`AJn@wAGP\cA^Z\sAdBqA_@p@f@sAAx@t@g@J!GN,GW qcAz|AMKy@Ya@WAe@Sc@KIDu@GM?KKCHICQy@A[f@AHMEKSBSEGa@G
YLO?!GN,LR _t@f_AAG@AGM@MPEMWCYKC@CVIICDILDCOLSDFFENBDIPCF@CCBEVD`@QJBJEp@ZIIFEGKFI?MNCJQH@K]GCFECMO@_@[U?MG?WL?JO
!GN,ML olAdfAB?@JNARLFCJSJKDKAOMEMQICCSV]N@XSAIMIEIC@EIMA?KKM@EEECI`@oAB]GEKAGIOe@?OCCQESRGOB[Pg@LERDDC?GFCR@FSNCt@HBM
AI\MDOCELCH]DHBKD@@TH@BHLDBF^NA[OI?[DG\ETFBEf@AVMAQLCDWRGLD!GN,SL _t@f_AATb@^CTDHD@CBUMYGOKCMGC]VY@SCE^OAKIQAOP?JCCIFI
?KFON[LOVSDCJ?bCL@Hj@KZHd@DFV@HJND?BJFVDFJD?LN@VJBDC@BLHJPGPFP!GN,SN enAxtADaCFCNBHE?MME?GR[@WLKCWLUGa@KQBSEOF_@Io@DY
!GP ydBt_Kr@BNV[Nk@DKKNe@!GP ydBr_KOGODKMFIVGRi@Hz@ELK@!GQ sMg|@pAAx@f@FYD\lAn@Zm@CKIGCC?CJYLH!GQ mVwv@VEtAr@Mn@]@G[u@
QCq@!GR awF_|BrCsC_@OTcAd@tAdBuAg@_@f@g@]oDx@cDj@dAoAjEzArC~AoBrBGPa@y@u@|BcAsAg@jAeBcF|At@wA[gAwAhBa@qBnA{AgBIiCtHc@k
Bc@n@[Ub@w@N`@Oy@mDxCsAAa@aAp@B~AaDeA`A|@qBqAh@h@cCs@fBeAVq@uGt@sD!GR s{EmcDb@dBk@DA|G]t@QUJfA_@NjAj@j@oF^CMyG{@_@
!GR _}EaiDHC?HLFIHEEM@GFYOOAEKR?RJNKD@!GR }aFynCLQBFN@?JMNY@IGNM!GR sbFmoDGBV|@b@j@NO^D@S]_@?SKD{@a@!GR udF}wCCKNCFj@K
AA@ECHO?GKJ@K!GR ueFoiDHOF\JNCNDJLBGHIA?KMMISCW!GR qfF}|CG@KE?BD@AFCCFPB@?CDHH@BQKO!GR ogFq~CJKV@HDHR_@TWe@!GR }iFw{CJ
[KGE@Kt@FCHO!GR kjFscDECJ^AXPPD?Iq@QU!GR yjFahDBALr@MPDTKBIOC]J_@GBBW@FDC!GR ekFsaCJQDAETDHHA?Da@f@G?MQNG@SHI!GR akFe{
CNDa@b@CJQDEQPM?SL@BGHB?E!GR }lFo`C?MIC_@XBHGDIEWPX@DHINb@H?OSC`@KASHU!GR yoFmbDMXB`@J@Z]NDBNJAJWKSK?CIe@FGE!GR ipFs_C
CCHIE?AIC?@CO?BBQEMFLPh@JGG!GR qqFgyCD?@BCJDDGFAGG@EVECK?AEFMJCLS!GR emFsxCW`AsAPWpBu@v@d@|ABgAt@qA\G@mAtAaAAc@YE!GR _
sFieDo@l@IGIJ?f@J?Bn@LNPIHa@UY?QVd@JODkAUTAIPICM!GR muFq|BLCMf@[Nc@f@GGEc@DSHBFPH?BQDDXGF]!GR eyF_~CN\KJ@f@NGNBCUFBBMI
DMMDEDFLUW?OSG@!GR y{Fq_DD@BTOXE[BQFC!GR q}FyyCACGJCPNTN@LWG[W@!GR,MK kaGgnC?PBNb@HGJHHBZAZE@APFTEHHZHBPTF@ANJTELATHR@
`A!GR,TR s}FwaDAMSSIC@AEC@GC@EMEDGGGFGAABECSBCQOYBIEGq@DBBKVECE\!GS flJbcDDCD@Ib@CDGEAWBKF@!GS xtIr_F[IBb@MIi@n@IXVGA\
WAHd@Se@Al@KKO~CIOAfAFx@DsAXNCyAT`@p@uDhAkAEg@Qd@?aAM^!GT ytAbrPc@~AIrCk@vAiA`B!GT ibBtjPH_@Z[]I?MWVn@mA!GT,HN cyAnmPK
?QUAQYC[PSKIBKEOe@uAqBSOCOGC!GT,MX }yAp_QCGUI_@DKGS?CIIEg@Z}C}AAyFEICBGEIFEGCDEICDCGGB?GI@APGB@DE@@PECCFKC?FK?_@XEVEHE
A?DD?GJUNAFQPKBANC@ELAA?wAoBA?kJ!GT,SV ytAbrPU@SQWc@BQG?QKKa@MFEFCCI?ACDCGG?MEEDG!GU gtAqh[HK`@`@`@F?JSHICEDQ_@UKAI
!GW qcAz|As@An@j@o@CFf@o@[Ln@q@cBWjBi@{AZCHYm@Lp@|Dy@q@XpAg@n@s@{@b@nA_@t@!GW odAjcBM?CFFBCBBBHB@BCAA@FHJK@GECD?CMM?
!GW }fAbcBKCEKBA?CXABLCDDFIFGK!GW eiA`dB?QEG@IXH?FGFADKB!GW,SN enAxtAAdHn@~ACjBRd@?r@DJ!GY ga@xdJeCGsCzEdBhAgEe@kFpH
!GY,SR cK~_JORAX[PQDEHMBEDYB@HYB?FSFEA?HKA@FEDKBEGEHI?ACOFEC?Je@AKDBJCJD?BHI`@YAGJIDIR]Hi@^]DYWU?o@UUFGHEASO?MOOBOCQBE
Gi@GFSE?GDCGIQJ?DFC?DO@AHOMOC!GY,VE o_@rzJuCbCGKWMCOIEAGMAOHSCWL_@OAg@GEI@Hi@MKCQOY?GKCIKM?ILCTJLKNK@OGg@XSYSAOKA_@[[M
SASUEIGIYGAu@f@!HK _lC}hUHUJ`@HGOUFOTFERRGUf@Ad@]a@!HN cpAt`PIGGNEIAVc@POYG@AJJDAZS?RLGX!HN w|ApfOu@v@Yx@Ra@NIe@lBZi@@
Vy@t@\_BqAnBc@lCGhEr@fAa@rFh@|B!HN,NI cpAt`PCm@BGUWS@ICIODOEGI?GDKCc@DEBUCCi@DYAMu@k@ESJ@PS@MHGDOGCEDOCOg@GCGOSIIKG]GA
IHOKM?AEDEIKCA?DCEEDMEQW?U\Q@a@D?@IEMMIHCAMOAHQEMI@DM?WG?BICMEB?ICC@GE?CCBMGCII@CKCDIIMDG?O@B@CC[!HN,SV cyAnmPLi@IGJCB
KXK@QNGAQJ?FKDe@X?Ki@EII??[VOIg@HEJQv@PBA?IHAHR!HR kkG{lB}AjCQvDkCbDMmA{@fBgB^k@~@Ej@pBpAoC|@!HR chGsrBiAxBG`@HG@@m@jC
IHh@sCIP!HR qkGajBHMAl@DVEd@?BGMAN@cB!HR qlGegB?C?cBEzAKLAR?FFKENBXL{@!HR wmGseBJi@Ak@GGMf@An@LD!HR quG}{ALI@BR]?MBDJG
@GEFBQKHDO[h@JKCHUZLa@IFOZ?BD?CDSVX[!HR avGuyA]Ja@CMNYD?HJD\YHBEPD@p@[FOACCB!HR }wG}zAESQLCLM?ALACKBAHVBFRJOCULADO
!HR,HU a~GcuBBRDBEVPPN`@Id@BXCd@BDGHG\G@IJ?b@CB?FC@?HCEAFULE^[^QH?NORGZ!HR,ME _iGgrBL?LK!HR,RS a~GcuBDDDG@HFB\YHJH@DGE
OJQBDALF@FEDHB?DSFCBKHk@DEDB@^GTHC@RJGRADGFJ?NFE!HR,SI saHgfBIb@JTVI?PCH@NH?DFFf@HL?TRHLU\FHCBH?b@FBJ`@FC?IFGFRNEFKDDB
d@INEZFF?NCBGTE?GLMBLNLDHRC\DXGVB@@CJPGX?ZED!HT ezBn_Mm@jEV~Bb@Ad@mCnATfB{A[|Jn@l@nA{Bm@k@B{Hf@y@!HT q|BhfM?INa@D@If@?
JEJEU!HT auB~hMXo@Ji@CCUF[dABNJ?!HU,RO ujH_nCHFDNF@JT@NET@DFBBXHJNHL\DBRAPZXFJJPXDGHBDJJ@FNLDFELRDRVHJEFRRFHTGl@DJH??D
HH@JGXBD@^DF!HU,RS e_Ho}BGZ@LCRDZGV@VDJBADHHL?LHH?TGJDFD?@LDAAP!HU,SI saHgfBGBSXEGMRG@KECJ?b@!HU,SK omHiiCBH@\F`@GNWPA
LGBCN@RHJCFDTO|@Fx@?DH?HJ\RDHCFBRHBLb@C\IB?LELDTPDBHHtBLRRAFMHXAZF|@?pAOr@a@l@C^@D!HU,UA ujH_nCEHMCGHEHBZ[X?VIHK@AFGA?
Z!ID _Ys~UJKDKDC@EEKSB!ID jx@yhWC]IMGCUm@!ID hz@slWbCxBB`Af@~@A`A]I[o@Gb@oASy@eA!ID _Yy}UAf@|A{AQfAb@GGrAJJ^sAf@b@ZeAt
C{A|@`ApE{Fb@|B}@`B|@[Jx@|Bt@pD]DbAtA~@k@j@dACrAjBVq@r@d@BaAfAPCj@zA@_@^|@Y|Ax@pBdGeDTHx@e@Sp@pCy@BRr@eA|@bBnAQvAn@x@e
D^v@b@CdG_BCiCjA_B_@_Bz@C`Bc@@Li@AGm@lAu@Lo@q@}@hAaBLsBqA`@v@}@OmBsB!ID fOapZq@lFoDbK`AnC|@KV~CvC|AnApBYvAuCr@dAb@_Bt@
kCRaAe@}Bz@iAzH|AfFtBx@XmEfAFhAiA_@eI\\Xk@`A`A{@vAlAdBCxC`BiD`DSk@kBaBK{AeAnBj@hAaAPgEb@~@`AkB`BaLzA{C`AAIy@Pf@Lo@LZ~C
sAXy@Xk@I|Bl@gCHpBfAsApCb@cA}@p@c@_AuC|@^vDeE!ID ts@u`W@EDBF\PNCHMEKQC]!ID |q@k~UDEFHZLBFCFKCIDMAEM?S!ID fk@wqVCCL@APD
@CFG@?JC??IMAN[!ID fg@ghYI@SZJRNOAETOKAEI!ID `f@{fYDGHN[Z@FMEDHY@CEF?EKHCAELFV]!ID ~o@wmThBkJQsHzAsGk@n@wCAEzFg@hAcCb@
c@~Gu@XNbA~Ax@Y~GQ`AeBp@iAlM|Bt@r@nBd@aGrAThAcHLuBi@sAl@iE!ID lDalVoDj@Pg@aDk@s@m@h@y@mBs@dBsK]cAZsCiAcCiBmAHg@f@MvExD
XhCq@nBA`Oz@bAfDPzCyBBuAyBeBXaBiAaEf@iAx@Z]|AhEdFQlAhGiFvAr@lB_BO]`AKX|C~@DShBaCOuBvCsCi@ObBv@jAz@m@xJ`@|Ag@NrCcAhAqEw
@aDXLpB}C`@cDuB{Ec@m@g@n@W!ID oJ{uRmDpCTf@sBr@yDxH_ASaDtCB~EqA~CJnAxDgAjDuDRoA`DoCtB[hBmEhHiAx@yBjMiFdGcGdAQ|E{HdDeCA_
@qA`@v@yBeAWzAyAgQ{@sBpAWrC|@\b@f@_CeAe@jAuDVFlBiA~Aq@CAm@c@`Aq@iBy@Js@jAt@zARdAu@gBo@VWfBuB|@_AhCsBjANp@hA[!ID f}@}qV
n@LTt@kBbDIhBa@^_@m@S}CdCeD!ID zt@gkV?MLF?FLAFBEF@FMACEABO@LMIC!ID ft@gjVFEDBCJDH@ELHJE?PMCSBEGS?AGHA?OFA!ID tr@}aWTDB
DAt@KCQWDe@!ID vr@}wUTUpAn@RMBVODTBYnBSABo@y@Ji@s@FcA!ID xt@_hVF\eANDj@j@Ns@BNbAw@lA\h@nAqBN|Aw@d@OrA\fAxATPcCc@yCy@q@
t@??cBSh@AyAYI!ID xr@}_W~@j@v@lECtJYRaAKc@mBhAwEa@gBf@u@cAuBSKDf@]Wj@a@!ID xr@sqUXOtApBe@Ee@l@O`Au@\LqAYaAl@uA!ID bj@i
qUF@Eb@DDDI@FEFJDEBGAALOEAG?c@JU!ID z`@__SG@Qd@?HFHT]JEEC@QGBCE!ID dTovUC?FEl@FULQGIG!ID fV{uUb@A`@j@wAL}@SS]bBE!ID zR
orR\KUVQAKRSJa@@EIp@o@P?DNFA!ID xOiqRJALNAPBDcAHZg@JG!ID hM{nRPEUb@?LGCOPCES?AMHKd@QDG!ID zE_mTFC\v@GNu@K@o@TG!ID dImk
RT?QBCHZIDXWn@_Bx@o@MGo@lCiA!ID zAsfRT?GHJDKZAK_@CKMK?VOR@!ID ^ofRVOR@cAh@EFCKBI\M!ID }BqdSP@DTED_@G@MJG!ID {CyeSFCPNU
NUAAGRQ!ID _DacSTFSV?hAOTOQ_@DCQVI?]h@y@!ID yDqcSHGHFg@bA@`@YSAOVo@TQ!ID gF}iSTBCBNBCXKHE?BIKB@KKEJKK?DK!ID {EamS`@ARP
EPKDCGCLMMDj@QFUa@BUIMPAFK!ID wFm_St@?DR_@Z{@B?O^c@!ID oGs_SNA@D[\Ml@[PRyA^G!ID {KwzRTK`@JLPEZa@PYCQm@LM!ID mLi_RPADBE
?WTETCMBGCMNI!ID _N_zQUJFFi@j@DJSASl@KEEVP@BNb@QLw@j@s@G]!ID wQgtSBI?BNBBNDE@HG@SCEFIADIF?@GCC!ID oTe~U@GDA\DOPMDGG?K
!ID sTk}UGACLIHCVDHDADG?SFY!ID uXs~UDID?JF@FONQMFG!ID eWodTd@NDZIPQSJQKBMf@]Nm@o@TGZ[V?!ID daAebWPCJ`@LDRn@C\U@Mo@w@cA
\D@E!ID d`AcyV@KL?PV?\GFM[KI?K!ID l~@ubWFGHJAHLCD@EFFHM?QMGI@E!ID lr@qeWF?BZ\REDJPRAINLPKb@c@s@EVIGC_@RHBM]IDKMSHY
!ID rr@ygWGCGHf@\OL\XCUVGAQk@]K@!ID bs@ccZL@KbA_@YEU?EVCJK!ID jr@amWX@VhCKRc@k@F^[Q?QNEKeALc@!ID xq@q_XDGRRId@QNCMFe@A
M!ID xq@mrXAMPVF`@J@FVUQEKOCBGMMFID@CE!ID fp@ojXHCXNCP[RK?GGBe@JC!ID ho@wwWPv@\PQrAXv@eAg@FgA[{@`@i@!ID bn@kcZF[bBb@`A
fBBrCmDyAg@}Bb@k@!ID dl@_vXEKMF?Xf@V^h@^JJM?Zx@AK_@NGoA}@mAI!ID |k@{wXJ??@QP?TCFEEA_@PK!ID rk@ccXAECAINLPDCJQIGEB!ID d
j@ygULM\p@?r@VREbAOHPAMnASFa@m@BaF!ID bh@ogYJCBRf@PJVQViAGHSQPo@Bt@gAXC!ID bd@mpVXApANg@@QFsAG`@O!ID dc@_}XXBDFIBDDODQ
E_@LBGCGH@@IXK!ID ne@giYh@\q@`AQQUNYQOb@?]w@_@@WPMJJNWz@BGPBHZa@RNEM!ID d`@k_Yx@LXXXBZV{@QKE@GcAUCEBG!ID r_@{yV]NDJI?H
LFEVLh@_@COm@A!ID v]k~Vn@b@ZKVJ@J[DTFIJEGH`@}@Wk@LQIYaAz@M!ID t_@u`WLK^`Aj@HCd@]L{@o@c@JsASm@e@h@_@l@CSLBRxARISPS!ID |
W_aWRIRHHJER_@POOFMCS!ID |TaaXV?CNJEHFHZYSXh@AJKBOMUeA!ID tTgzWd@Df@dBm@bBkAh@[SGuCXq@VFHi@RB!ID hQe{SP@@FKZIEEKFS
!ID hU}pXz@HkBxDEjA^Bs@xBr@nAmA|@~An@kAP}@cAKmD^Yc@gAh@iDrB_B!ID |PycTs@d@ItAfAV?K|@@Kk@WId@UAQQ[u@O!ID zM}rWNA?Lm@Tc@
FQMJM^Bf@Q!ID jJqtWTnABbBM?EPOKHyD!ID |JumXMQ_@Rf@|Bd@sACYSOJEEMMP!ID bJenWRAJ|@Gb@Tx@AXYNg@IG[ZiBQMTOKMHG!ID `JivYDIT
|B{@hD^}G!ID ~NizSdA`@^]Fj@y@jBeCh@A|Aa@`@wAuAr@o@s@TGi@zDqAXyA!ID |H}_XN?FRBfBS\i@IDKW[r@gB!ID zF{bWBI\BPVSVh@HIXQMe@
Dx@p@]Ps@SEw@n@G_@WD]!ID lEujYFD?DOCE@CJBHLDRQ?MIEI?!ID fEcrXl@BVNUf@u@TOo@B[PE!ID zCgqXBFDAFLJrAYOFGEGBECG@e@KBBW
!ID xEksYXj@Gt@cAVHTSf@]PTqAIQhAaABc@!ID rCszWHCBFGV]G?KB@JIF?!ID nAqxVLMFDEJBC@BEPJF@JOGMMBECM!ID nAmlSJI\PGPPJWBKNOC
IKNAG?@EMQLO!ID vCi~WXZ[VL`@c@A]`@]CNYWMBK^UZPPIC[LS!ID dBazWIKMAMDGIEPFRZ@FEJ@CQ!ID t@egSDIH?F\C\OEMMH]!ID n@ssXHIPRC
t@w@dAh@WNg@Nd@_@L\Zc@DKz@?g@M@FTQGO_BPaAL]N?!ID n@ynSFO@PFCWf@Jf@ORk@Wj@i@?GIGRO!ID gEacRjAJH`@q@PWh@aA\]d@SgAfBeB
!ID h@}|WoEHkAj@}Bm@gAsAdAf@X_@pA?hAjAXk@sBeAc@gBbBBz@`Bj@}AbAk@m@dEjCM`C{AkCxC!ID oNicXhAVTz@u@Le@Wa@q@\W!ID uTipWFAD
FKTWAQRMCJQh@W!ID aZ}wWHIVTZ@BVK?_@WGP[@]G?OJK^@!ID ~HocWBCNBBFAL]@OGBCRE?E!ID _@}fR?s@HGD@@\C\KBAE!ID,MY _Ys~U?i@
!ID,MY _Yy}UEXa@n@DF?fAGPDD@PMLHDD?DNQRBNCRTTKFCRGFTBHHAFLN`@FNLJIl@Hf@K?FLF\FHGXJF\ILh@`@LEHFFAJ@@QPKFRTZ@HL@DXVDPE?K
Z@J\\@PHJJLAFBAHMXPf@INDb@RRTd@ORBVKNG^GL@XQKG@CFAVFHE`AZ|@B@DGn@RDb@RPBJGZDNFFKD@RM`@L~@JNHB?NDFCHFJAFIPMJARc@PIVOPQF
ANg@b@c@BCNQDe@W!ID,PG fOapZjVAPD@FDGD?LJBADHDCHB^M?CD?@GxL?!ID,TL jx@yhWVBLNVF@HK@KF?FHHADOJ!ID,TL ~v@wkWN@DCEWIGLMX@
BNCJBHNAJIZG!IE ewIhl@a@}@]vATWAr@l@KTj@_AG`@JKrB^b@`@YZ|AFgCx@jB\]E`IXy@l@T@kAzAzBd@aGbCpEUmF`BtIDkCfArBQwC\nA\b@c@wB
|@r@GwB_D{L`@MMqBa@ZwBeBcFv@!IE epIf}@?GLFERK@Af@AIEEBKC]DG?BF?!IL kdEovEiAm@kDo@IUm@I!IL wwDoyE@@FDB@?B!IL,JO skEo~ER
f@NCDDDEPDDA!IL,JO ycEs|EP@ZH^GNHJ?LLL?f@Td@LLCVDVCPJ|AX!IL,LB ymEmzEAa@FMEYe@MFIOSCMMI!IL,PS abEauEOSM?EC]e@GN
!IL,PS kiEg}EE\OBCVEJN\ZJNAHH`@IHBJIH@DHCSFUC@@GK@?AHGN?FBCTR^l@RFABICm@Ym@?M!IL,SY yoE{~EH@DHBGFDNKNB@GTAHETJPL!IM }p
Iz[Wm@SOKLKEFb@\b@^NAa@!IN iiCskP^\dAa@]j@d@\mBIb@Xm@IEB`CP?No@G]DnAp@{BHq@x@`Aq@vCvF|BWjCxB[v@b@k@b@zEz@\i@{AjBfDvHjH
zAhDlBNp@pElBp@q@T|@Pe@Zh@lAhHl@xCs@c@r@rAw@zJ`CG]pEEFpBzCjA\uA^UJnErCdAv@lBeD`EiGz@cOxGkInA}HbEwMnBqCOh@f@gACPs@_@x@}
ATuD{@}BlAiAqBPrB_Ac@@l@y@sASfBPp@f@_@v@|@`@{@rAf@`BnG{HfJc@Yh@[y@aEkB_AdAzCSfBwBzCuAoAx@bBq@Z!IN {j@_jQh@BJLa@JQVa@EK
]j@Q!IN ibAuaQPAJJFEJDA^SGGFU?MIISXK!IN _rAqdQj@@AR\JJObAEPZPMr@^tBFiAf@MIJIeAK@U]LyACiBUo@_@b@MHRLM!IN ufCieP]MAERCJ@
DDHAAPM?!IN,MM koDg_RVDTMRD@FE@@J\^BLXX^Cr@k@HEF@?NO`@CDKAOLELBJAJJNARFt@LXZPHZRNBNJH@NTNH\CJJNJ@LLLEVDLCBER?BIDARNDLb
@ABHXTBA@FLJDRLHd@JDEDUTCj@TNBDJRHFHf@PDD`ATNHJ@BDIFI\?TMP?RFF@TWP?HNBPK`@AHKF?f@DRAHD`@@RHBH@BIH?HF@XGTRR@LGP@VMX?DHF
CAVPAHJL?EJJDQFS^XDFL!IN,NP w{DgyNBNEF@@DDDABBTTJ\ZPHTJBRGb@b@RG@ETBAFN?BPXDJLNAPWBMRS?OLOS?CMD?BOJGJS@QJG?MFCFa@d@YBB
BC?GGC@GPMP]BMTa@MW@Il@iAAw@f@M?YHY?WT]KOK?CE@g@Ts@CEKHAc@MM?GLM?GJKL_ATIL@LDDCDWAKHSJEDMB?CSBGJADCBSIS?IKa@HQ\AHM?EDC
Oc@Le@EODGHa@Vk@EE?OIKQ_@TELGAUJOIKEKHa@GQBIIG@ICIPU?EOKYE]MYBYLWTi@MKDKEIB]QYIO?AF!IN,PK _tCciLKOG?BIICDCEO?y@_AAGC?I
PGOKJKEUFSEU?w@T]?s@EOSIS_AC[BCFDPCDI@[EQI@IO?OIOE?CRM?IDKEGOu@Zi@LUVMBKJu@?GJFl@GTu@d@WCWM}@AKR@n@S^K^MD_AKKIk@u@_@[o
@Ug@o@EWBMPSNATMFW]oACaAQ}@c@GQOW_@{@UWQw@sBaB{@mA[Oe@Gc@[g@M@MFCHCACKE@?EQMCKOAIQYUE@CGIC?OKGAOOKGOGF?NKDWC_@Qq@XWKMW
IE@OQIBGCQEEAGC@AC@YGECQYKSVQh@BTCL@VGJQDo@KAFLFBF?LGJBPGFKEWDI^[\M@OU_@KKBS^O@SKE]GKKEIF@p@IPK?MUG@OHCTIJIECGOCGMO@Yu
AN}@JgAAe@N[J}@A[a@k@BYSy@DSASOSSCCQBMMQGEKBCEkBt@!IO bm@}cMCAD?FHE?I?E?CHEB?AHKBAP@IG!IQ gzDinH@E@\Sx@F\QBCBVC
!IQ,IR cgFyvGJ?FEAGDIHBNAJHF?Ha@LIZJVQA[BCXG@BDGP?HIRD@GEWBKJUVSI}@@KHGEWDINPHn@R?AFHCFBTOJOPB@MPFBCHZERF@DFHAJBB@CNL@
DNPFLKRAGf@R?HNRG?KDGXDFA`@^DG?M`@YLEJMJAIQ?MD@HIJN@IAMHILCTWPAHJ@NHQD?FFFCAa@Li@Xo@x@iA@KCWBMJMN@TUJBFQz@q@nA\rA@?cAh
B?@WXM@UTSHD\MFO!IQ,JO qoEiqFlDy@DNZIBCGe@TIVZ!IQ,KW {tDyaHcA_AoBy@Qk@A}@Tw@!IQ,SA wgEusFf@}FfDkItB{C`GmJZmIGa@
!IQ,SY }fFwgGHCvAjBDHLnA`@Tx@Fl@U`@ALBRNp@JxA?lAl@Lv@~D~J!IQ,TR }fFwgGGg@i@_@CKDEDYIa@J_@AMN[@u@DKCOQS?SDQFKLAFJF@TI@I
MKGUS_@@WDG!IR eoFmpH`Ds@l@uE`CqD^cDiAcLLnAPw@K[aBV!IR o|C}_KZb@mAjD^NU|GkAtIoGfBChCbChGi@tEwDzF{@rEgEvBWYQx@}@CuCtBb@
jBcBlB~AJNlA!IR wgDi~IFOr@bAGLd@tBU@[aB]@F[Q}@!IR,PK syDg{JxAwAFKR@TMNQFBDGZKTOj@o@V}ALSVWCc@r@B^GbAEZHHCDFFKBQIy@JQNI
?JHDX?LEBL^BJDAlAFHFv@JXDAHHJCA\JDNr@pANHPTAHD~@BPD!IR,TM khF}oIB{@EIASOa@?WO[OCIBUMO]UWCQUm@Gy@Hk@C_@BQCUEAKDO[D]G[FO
Fm@Q]@Ed@WP@BCH]?e@HU?ONw@BCPEH]AWKIJ]CSECLm@Rc@ASHI^ANSD@@SNGEIViAr@k@VM@E?eDLCh@Fn@MLHF?FFBKJIVCRDHG!IR,TR wvFawGO^I
J?BLTx@LDRET@VDHNKPAHUV@FFDANKFMb@FFKn@@BMCIFIPPR@`@XNDBCB]HE?EFAAMJQPJHIXBFMDC?GPSLHNC!IS w}KhzAE~@n@xAmA~BDfBhAUOnC|
@nAu@tChBo@mBxCXxBTLVUTJgA|DrA[L`CtA`@w@lA]_@F^i@z@DyAg@EC|@Iw@yAzEAfBTn@NcDHxBXwBd@Cy@zENh@Nq@HICvA`@wBGbCf@sBW~Cr@w@
DpCT_Cm@mGb@iDv@jDCeD\R\|L^m@Q{GfAq@UWFE[eAB]`AtBO}AFe@|@vBGbCv@A[iIJ\H{CXZ`@gAZcHWyCs@q@CuDwBiGZkBmAcC]n@?eCYh@?eAUhB
D_C_@MEdBK{ACvAm@oA_@~B`@|@w@m@FdBs@k@UnBq@qB!IT upG{m@UqBiBiCpAmGvEmAjAcC`@HTmBpEsGCgCzAaAJsA^XSwAtAYh@eAIgArFwBh@jA~
Bf@NsAcBeBiACm@{BkAHiAdCeCsA^}D`BaBcAa@eBdBeD~KwAi@_@vGgBbC_EzAcCtFyBV[s@_AjAa@W}@iDb@uB!IT knFa`BbDvA|Ao@fAn@eFrOmA{@
j@sEaA{I!IT o|Fe|@xGj@UnBr@CZlAgAt@}Be@sCpAiAGXaAuAmCr@uAL^hAy@!IT wjGg`AEDJJCB?JD?AZDDBABWCCBKCEHOEACFEGIA!IT,SI waHs
tALB@NP`@JJNG?ECB@IFQ?OHBJTJHFICSBATHHALg@TUHFAZ!IT,SM iqGulAEIK?DND@DG!IT,VA ydGwlA?CC??BB?!JE {rH~KBKDAF@GVDD?JO@?_@
!JM qoBr{MPMJ`@Y`B^PIf@b@F]lBcA~@O~@q@}AJ}BHkAnA}B!JO wwDoyEDG@?LDP@@@!JO,PS kiEg}EZAb@HVEBD\GXN\B!JO,SA mvDmyE^yE{@wA
gAq@[sCcAc@a@aAeBbB_BfBcBoKYe@!JO,SY skEo~EHc@DC?GHAPKAU\i@LsAsEgK!JP {iE{uX_BsAaAb@?lAoA_@HpBeAPfBdES`@t@?Qt@fBsAo@~@
fBKk@eAf@OSe@e@p@}@YnAiAxARp@`AhB]\h@p@}AeAJg@U?[Vd@p@i@bAZw@}Aa@JNu@yE_A!JP mrEyhYtBdB{@vAb@xA`Cx@}@zBi@a@i@XPpAiAeCo
Ak@\yBy@IWkAZmCpAG!JP cvEy`YiAwERwDrAdAlA?xAkCuCsBQoBqAjAoA}@bAEc@Wd@gA\~@AqFeB_ACq@fBGcCcAVeBeBONaAp@~@fABk@{BmAS]oAo
B~@iDyAoEFo@aAZm@mALaDwB{Cl@sAlAwCCUlBlAZUwAlANBtAcALOx@zALf@pAhA]p@|@`@aA`BDjFpBxCnDzBxF_AvAuAaBZpB~BPpCpCbAUh@tC_AP~
@lJ]|@jFnIAxA`BNWkDv@_AqBy@^k@m@gD!JP enGan[j@n@b@fB\~EtD`CeCzGz@fDw@~A~@h@zAuDEjBtAxAc@l@oAa@aAjAeAUcA_CaA^d@aDc@q@mA
Nm@{@kC_@yBj@u@cAxGiJf@iEwAwBrBt@vAe@KeB!JP mwCydWBWTJGf@CA?KSEDG!JP sxCahWPJXDBD?LCBCCKJEIDEAIYW!JP mfDaaXSLp@f@Ib@XO
Xn@TCTRXAK]ICEHSK@QYLUy@MCO]QC!JP ylDeeXBED?JF@HIF]?CKRG!JP {pDuiXDADRTV?HFDDIJVFEUTCVAWCCCJEEQk@DGQUF@?CMEHG!JP s|Duo
XKDMZNV\K@IAQSQ!JP w_EarXJG`@DPN\BDPYBMOYAa@U!JP ejEanX?KBFPFDDI@BTGDQ]BI!JP mjEolXLGZ?\f@KA?HKSCN]IIDC_@!JP ekEodXDCA
VN@ED@PCHKCDCEAUAFGKUXM!JP emE{eXCMDAJNJ??DF@?@Q?ILCMK?BE]EJAVB!JP yoEwhXF?VLLN?LEADEAECDEA?EE@EEI?AKCA@AACC@AE!JP guE
egXAGDDD?@BPBFJCHk@GFAEKFE!JP iwEwjYDEh@XRKNl@K@@DIDGCw@_A!JP kwEahXLAZR?ELAFJCDAGE?BFG?FBCJCGI?EG?DOIEFOE@KKOJEBF
!JP uaFq`YJABHD??LKLOCGOLO!JP }lFk`Z?W^NTv@a@WAPQ@q@u@p@H!JP _gGegZ@AJFL@HJSFGAIY!JP iyGirZHBBJIRKBGMBMJK!JP }vEwfYDb@
FBBOF?IOB@BGOCG@!KE rIsbGt@r@ArAv@WLFfAlC~IhCp@dA!KE,SO {WydGzClBlAhA~UAjCkBXC!KE,SS {[o_F?ZK??FBDL@EP_@PWIE`@MEEBN\E@
j@rBZx@nAnA!KE,TZ f\}sFkEzGYJCTIAADGASUs@JqKlU?DGB?R!KE,UG kYksEDIRGN@LIJD@WHHBEBD?QLGCKJSZ@HHz@IJSd@ILKCIDGp@Q@KLAFEL
HJ?p@SV@JIHDj@@LFJLNBHJVEF@BVJRJBAHBBVDZLJPRHJRb@LLAn@f@r@KdBJbAA!KG,KZ ufGitNm@x@Gj@At@UNOZIDM?ADD^Gz@IRE^DV?v@G\BLGR
B\EZBPA\IJE^BXJVBVETDLCDAXCxATRBNGvAY~@C\W\G^Sj@JEB`@GLPLR`AZNRA^PLA^QEb@K@CFG^@p@UZEp@Od@@d@Op@B^HTEb@HLANLRN@FZPKBBC
NPDLNJS!KG,TJ quFekMCVDZHFD^ARBJA`@Eh@DHCJDFB^ZPIDGTQFRn@?JIFKGM@Al@EBKGKLBPNV?\VVENFXCJM@CFMFGZD\HT?@S@LHCTFJA\G^@PFR
?LCHDJC@[?MJOA_@MPSCQUFSKDKUsAL]@QHOHi@F@HLFEGCGUSECEKWA[GIEB!KG,TJ gxFswLDWAOF?HVOPEA!KG,UZ ozFozLEQ@]KIBEF_@JO?MKGFE
LA@GGMMK@c@C?EJE?EOOKCMAOBA@HFc@MGILQ@AEHMHc@ME?QQEQy@IOC@APEHHXG?Ah@QTALG?ANILHFBVKCYDAHFNGH@T]BURDDEBBDKCKB@FHDJGTHB
LIRj@?BDIJHHMFAD@BL@IJER?TKN@JU?WRJj@OTE`@EBECYw@OKS[E_@UGAYWs@GAQf@FR!KG,UZ }xFu_MPDGPCAEU!KG,UZ gyF{{LAKJLJIF@@TCFBF
E@IGE?ELODKKNMFS!KH c`AykSw@rBf@p@WVu@k@u@d@v@X?t@mBGYj@a@YSd@b@C!KH,LA {zA__TLLPFKVRL?FLHDHGHVRCDDPWRO`@ODDFFA?FBADDB
TGNVJ?TBBCLZGJMVMLLJ@?`@QTOHAVKPHT?N_@ZOB!KH,TH ygAebSCCSBqAj@c@EOGa@`@MTUE[HME[T[Hs@BCCAc@GQKJQ_@c@MOSa@IYk@Ek@EK@EIO
BMGG@EF?Hk@CEAIBEEU@EEGBCCIFg@AG@IKM@KCCBCEKJg@NAPMCIWO!KH,VN {zA__T^@PHDB?HNFRAVFVEBOf@APMd@QXAdA\\ELId@EZ@XHPP?DOLBT
DJf@f@@b@RL?f@BDCD?HTIRFREEN@NGHIf@XPCLFJD@FKTC\DBIHAFQVSECFILE@JF@^KI^OPJB@De@XNv@CJVPGLE\GBLL`@KNZRN@NAf@RN@F!KI _Jl
u]FA@L]~@I@CKJBDUGHCEFGM@AEFAICM\?QHUTFR_@!KM |kAupGFKBACd@IFKABQHK!KM dlAiuGY?_@JDJPFC^Pc@XUEE!KM zhAunGJEHJc@j@iAKCO
FEh@@h@Q!KN }jBpfKDEBDMH?JGLEDEAEEJSPM!KP syFihWdBu@e@Uf@iCzCz@B}@\i@GjBvAXT|@FsB\v@FiBh@^q@mASZx@eBQoB!KP kpFgaXsB`Ek
BWyEyLcDDeCoCBy@!KP,KR kpFgaXFNR?NHRd@@n@GHDv@CPDx@LVPH\^FPT?!KP,RU yhGynXRKDKNABG!KR kpFgaXtHuEvHCzAxA_@nAhA^o@hAPdAh
ANu@VvAb@Qj@m@Y~AnCu@AD\[VFeAWr@K}@Bz@aAVRc@i@V{@kAUj@q@iAO~@Ck@MYMjA{B@`@b@c@`@o@k@Rm@]Nz@eAm@e@c@hAUg@Up@yAI!KR gpEm
xW`@TLl@FbAST_@]Ka@G}@N_@!KR svE{tWPDAFJR?LEAAHYY@GIBFMCEHE!KR sxEm_XV@?NMFJHCD[DMMDGFDDADGAU!KR {xEucXE@@DKCQDF@FNJGC
NFNJGEMJFDACEFCBFEUEDGEBIIBCE!KR _jFsuWEG[BITBFL?NIBHDG?Q!KW kqDumHSNSGw@l@aAJAnAk@u@Fi@yAl@!KW oxDamHUAe@\?LHOHFAJHAF
J`@UDMOS!KW,SA {tDyaHTsDj@WZERQAwC!KY }wBbzN?GFABZBF@VO?EDCA?EPEEOGBB]!KZ }cGwfIeEWFc@yAbH}@EqCzA]pBm@JJkGeAvBiB{AHoJi
@hBeF_Bs@x@\`D}@rDrBtGIdBr@N!KZ,RU yqHw`PWHEN?\GDKRICGRO@Kj@E?IIIYCFKACZJFDRFAPh@VPKLAFHVO@BXEJ@NKJFXGRFVCFEBO@QTMBGTO
?AOMFENBLIHALGNARIRDTINO@SJMCWRKVEDK?QXO~@GL?~@LHFNCp@BDL?BDNd@GL?NHb@Mf@Ah@FL@h@EFMIKHMBBz@CHc@SI?@XGRK@BLG^BHLD?\BDP
@JINBNr@JFEP@DPMCLGHgCbBcBtAaCnB}BxBa@r@mB|E_@VASDc@MSSOI@ENI]E?Bl@NHFZEp@FHJ?\jB@h@DLLMb@nAEZ@VJFBNLD@b@LBDGTLKVE?GHA
LDLIBC^FTAZH@?JHDNZEJKGI^GECFEAEOSGCQCHGG@g@AIe@KAZH@@JH@@FCPDDGz@IFCFI@CDA~@DPHD@_@NGCZLN?PEBOIGJE??IIMGb@GEE@AFSRCZB
@HMPDBSBCF@@NSVCj@FFN@BJCNBPMDCXNRBJQVMAALG@CE@e@OACD[DEAGSEAKJARGPOBGFKCC@UC]d@G?CECRF^AVLJDRHLK\AVQZGXKbAJZMLEd@BDFC
BKL@?HKLC\PBDLF?@dABNBEBBJWB@@LNJB^EXBJNV@lAJRFtAFN@p@R|AQHDRLPEx@L??TFZLBTEDD?POTALLd@KZPfBCJBBFIDBFTKd@PbACh@BHHCBH?
t@Fl@BDJGFJHC@BMZEACGCACF@pAP?AZKLBHAVFFGDALKJ?NF\NGDBGJ@\BDFA?SJWB?PP@JH@@DCTDBPoAGOA[NKL\AJIJ?HXRLCBGBc@HYEYLWHy@JML
DJXIZ@ZBLM^FRE^DR@VHQ\l@FXJDFI?OTADYPCLONZDVNTA^BNZl@?f@F@PM?KECJYBc@DEHFFNDC@SDG@sAL?JQBaADUXQFSHXjARHJX`CErAKVSFAVBJ
NHNATRDH@\HRMLAUE?IV@`@GLCt@IVMJ@PMB?LEBMIK?GNAZG@GJDPJHGPBVGd@HF^@A^JPGZSJCLOHDNBf@C\BFLE@BAPQVFJHADNLDE^d@Nd@rAMZKH?
^[l@ODE^KNK`@DTHCBHF[b@?TGJPBPEJMJ]GKMC@If@QXUFCPMNEt@MNKBCIC@I^GFEn@B@?VFRCJCCCVHT?VGLs@\ABHH?TJJAj@NTRCFP?FMDAFHV@^M
JCWECG@ANIJ@z@MPALBDDATGDVGCETH?BHR?FLBR@CDFHABBLbAXh@AbA\PNMHHHl@RXNb@?PIX@FB?FSp@E^QJ@@MDCHCPTPz@DHKX@JSRWFSTs@hA?TV
VFRFEHHNKLBPXLj@JJ`BVPg@FIHAHBRPPb@bBt@Z{BDADDJGHBDQN\VWJFXo@_@ILo@?mAJYr@o@FW|@a@`A}@LPB^ON?VDHLHBMHEBBBa@LU?O\aA
!KZ,TM gaG{|I?RJn@?XCJSNQZaAv@Q@GDW`@y@zBALP~BXtAjAjB!KZ,UZ gaG{|I_V?oB}NjFuNFGRCLKfCeD@G]kFNsF_@uAAKz@eAVq@rAw@U{@lBH
FFnA?@aBbBSx@QFGBQGyDBOGU^QEQFABDFCRFJPBOT_@Rm@GI@SC@GEIBEHQ@MCIWYOCMIGI]UCI@EQKQAc@IBCAYm@Gy@IKM[m@q@EULK?IAEa@W@UKU
!LA,MM ueCgwRD?h@|@@JAJ\FTJBPFCBDJ@FAAWLTCb@VZ^Ll@H!LA,TH uxAkpSOo@YQm@BIEG?CEEBKKCFKDCLG@KCOSK?@JEBQWe@IQFGN?NGFWHE?K
KUfA_@FMTSHOTa@E{@Fo@OW?MDSP[p@]RIN[JQPk@VAHFPIJSnA@PHLF?HKFXNDFLP?HDCPFRRb@JAENW?Ed@S\UPAP`@b@ET^JBPFFCBF@BFBELPEBBJ@
AFBPXXVQ\ANG@SKc@Ia@a@MDOCIDMEGNMHOIIOG?KMMB[A]UUPg@DIFMCGKM?EFBPGV?VXXKVFJCRm@PQIGIe@KSABBGLg@VADDLJDBFHBCHK?!LA,VN _
kCg}RREHKXc@RQJ?JULG`@CCS_@KZGGS^C\VCMJFN?JNBQH@FIJCFKd@WJk@EQLIBQLSAEI?CGUGKk@II?EDSFE?KVU@KJGHYTNDFCJPNDM?]LSXB@ECYF
QH@HK@BLABNLPFBBKJ@LXTL@RQXFNKLBPFHEPNCFINC@DJBBPPR@GJO?MHUDIHA?IV]@QLKR]B_@FIFe@PKDJXDNOJAJM?IHAHMIGBKHA`@YT?b@UHSl@g
@Xa@BEIG@CRETOLCFQEC`ACHEBMN?LEBMUO?EDAP?ACLMFAF]PEHSLKA[J?PJJZ?HPFHOLAJOPIAMDIJ?@OLCLML@?BJ@FFFADZLALSPLRE!LB ymEmzE{
BaAe@EASQM}@E][Oa@U@!LB,SY yoE{~EISMAGUE@GTWMKKEQBECKDYGAIRGCQSAQ]WKFGCIJMAMR?PCBGKIA?IE??LKJJH?j@CL!LC qvAp{Jb@?VLQTO
@m@]RG!LK ik@w~N~ARnAzAx@pCk@bBeCl@yG^YObAHBOgHmAY\\oBiA~Bn@}Ak@z@EUnBqBrLsE!LR gj@vfAxJ{MfCwH!LR,SL _t@f_Ah@HPAFJB\PN
r@@JTb@ZHTT\VPFRLHJA@DXHBF!LS,ZA jsDysDHI@KHCBMNOBSJADG^OPFJVNCFBJVNHN?BCLA`@bAF^CRFNANRPFPLGTTFAPJL?CZGN?VUZc@\?NSDMG
ALSFILo@VMNIC@CEC@EEGGYKQOMG@EGG?EOG@QQKC?EEBIMOG@UMMDOc@[@]OOCc@GMDGPE?GJIBMPM!LT ixI}cCICMDBNMMSDu@^w@@!LT oxIwaCk@_
@k@AJG`@@HDBC\V!LT,LV }zIeeDATKf@URo@~AIFKtBSRWJCFFBB`@Tf@?LEPFb@Mv@?ZC@Bl@Gd@@VHJ@HUZJp@I^@z@EVTpA?NPt@JRNF@Z!LT,PL c
pIyqCGDGGQDGBMROl@@LCBEAGNCVFL!LT,RU wrIimCQPW?]GKUIAKBCLC?EVUJ?~@F`@AHID@JU`A?TSXFR!LT,RU oxIwaC@M!LV m}IqbCwC?sCgCe@
mDbCcCXwAy@kCyBP!LV,RU {}I}nDYMSHM@KLIGGVSDITOGIVD^g@WE?ELK[YC[`ASC?b@!LY knE}fAdAgDMgEbBmJhEsB|AaL`CqF]oBgB_BcDb@sA]w
CuHz@iH~Ag@d@mI|@a@!LY,NE wnCs|AjAvCcBzBKVcAlH!LY,SD ohCc{CnK??fEbB?!LY,TD {xB{tCsW|p@vAhE!LY,TN knE}fAv@Hr@@XUN@JTl@p
BZRFLALBBTDRNDLATFJd@ZJ@dAY^ENBTJhA~@DXRj@!MA {dChiBeBQyAyAmCs@kCwAW@Z^{DoEgHuAoBuDkFyBoAcHaEwFeDuBu@Iq@v@uCG_DqBkACiC
qCeC_IoJgE[iB!MA a_Fj`@t@Q^c@h@wAJw@[aCRcASw@_@UVC!MA o{EdQT?FI@UYXZi@@]ISJg@!MC kpGom@@B@B?D!MD,RO c{GgoDSJENGUYBMFQA
QFa@KIDKMKAOKI?CDWEi@X[FKHCPQX[NEPMLOAETQFQXGDAEE@KLCECFG?EHCCCDCCELCAILI?ALEEEJBDOTAT@L!MD,UA c{GgoDKM@m@I?CGOLKQGCCQ
E?EMU?Ik@QBQOOPKAOBIEQm@FEP?DDBCGOMEHKKQ?EH@BKHKCIG?AIGALQJEEM?[CMEC?HGLE@GRC?EIGBWCMB?FGHAPGHIZUGEDDHIFEKQ?EGKBCNHB@H
EFKBAHMLBHCBOFOKUCGGEJOKCLQH@JFF?LQVQDGl@?HPFKJECCDFJADIGI?DZIFBPM@E\SZA^ED@RJREJNXG`@F@@PGTBHNA?HGJLJ!ME qdGaxBQf@a@P
a@d@@TWREXD]Q@Jd@!ME,RS }hGk|BSGKJE@EIDSKGEYK?MXCRYd@BVORATg@l@Mb@K@CC!MF uoBzhKAAO@@HDD@H@C?C!MF,SX uoBzhKEP!MG b~Bqs
GnDvAPz@zDx@pFkBlDPdCgAvBaFiBgJsFyB}`@eJcFMyAqAaGf@Ws@nBu@kB}@aNjBaDlCu@IhB`AMRBVjAm@pBb@Cz@vAb@g@nAb@B`@[|@Aa@TfAj@b@
}@X@e@f@jBhAwAAfBjAn@a@Vt@eA@tAzB`A[s@`AR~Ap@JJz@e@Dz@nACtAbB@hDdB`KoBjDl@!MG zgBgwHKAEIv@TVNC@]G[S!MG nrAamHHEAZ[D@OM
??IH@JGHB!MH ik@an`@CCD^K`@E@@@BCL[?KAEAO!MK,RS udGq_CBECGBKKIO@QGKk@KSR[@IK?MK?OEABo@Uq@FYMi@FCBK!ML,MR i{ArkAAWHMGC?
KIICKKKYACHYAgAW?WMQE?FU\Ub@q@`@Ye@QIOQCAqANq@Am@Ka@Aq@]DUQFE^B@_WcD_@k@t@{s@`EAaJ!ML,NE svBmYjLADFV?FBlA?VVh@PTANL\BJ
FJ^NNHN\BO~A@BN@JlIBJv@~@@b@DRI^D^GXP?!ML,SN olAdfAOAC@B@IBB@EFEEM?EBKKUDO?AII@BHICGFEAENUFGCSJ?DC@?HEFLFDHKLSAQX[NIQO
IO?OLc@EQFINI?ERYBWMCBEAAFMF!MM u_AehRfAh@qCNaEuAe@bAWa@o@b@Ua@gDXmDlAfB??H}ETm@n@kFj@cBa@NhA}BTeAjApDf@Pn@y@t@dA]f@vB
bBz@uAJfA\gALbATBb@{A[lAt@{@Mj@j@sB_@jB`ByHkAmFbAWn@eBEdBZaBxACcBkA`@Dh@i@[_@xBv@G_Af@CWKEcAHtAh@g@OkAz@vAQ_DzA!MM wbA
eeRTEFHCBE?AECDKAIFCBB@G??BFHABQK?EBGPCDG!MM whAgeRLGDBd@BFBEDDDBC?FC@CEG@QII@YI!MM whA{fRFCl@BIN@DWHCEGDCECFAa@!MM yi
AggRBKB??PFPGBKAEDQ?ROFO!MM smAmfRV@XTAHUG]FQCHQTCMCBC!MM kdBsnQZDLJFPXN_@@KS_@WEEDC!MM oeB}`ROCEPDJVCJBRQCCc@C!MM otB
}hQTB@Ne@`@G[FG?OLA!MM kxBijQRHFV[LMPMI?EPSAKJQ!MM,TH _~BspRMTKHDRPHBZMl@b@UHBHLFZKVBTJHj@BLRKPHJBXJPEFHp@KDOd@^@L^P@N
LRGDHJIR?LNNDDFNKl@GH@BXJT?NIFAFr@[BGKGBMF?DBPKPA@ENEPJHA?BPMHAb@k@RKFIJ?`@e@D@?CHADWZQFAABB@FEBHJ@VSH?PM`@EBCSUSID?JK
VB\LCXNJ?LLEt@FdACDDIJBLR@ETJH@HFALDJGJ@b@IPKTWl@YLIFM?GLGTe@ZMNOPALI~AGDBDLX@JML@d@MZc@T@v@OJBAQTBHIT@HMPBPLDPTBz@d@P
DTXHB?LXB@NVVLBVG\F!MN,RU irH{cP?[Sc@QBQOEc@@_@COFO@a@S??GNMKk@ECIFEGH]KMOs@E?GLEACBK?EIG{@SIGg@Ss@Ag@MIEUUa@?WGY@_@OK
CSOMGSE]Bs@EOMIIAEKNOHULSGQKCCG@_@^IBQA_ADWBoC^Mb@CDGFSXUE_AR_@?u@J]IOC[KU@GLOKUHc@JUE]JQIUBu@NQBKFEBe@Wm@M?Ge@FMSk@GK
k@]o@ESp@]ROGQZKDk@WS@[WCM?USA[SKy@GKi@_@OCCMLKLo@JQHmAXi@BuBf@yB@WLUEc@TkBJWLHZAVOF@DCNFDCNULHPCJi@RUD[La@?u@RO@_@J_@
?MKWHq@AOCOYi@Ag@GK?WGU?i@Qk@J}@A[Dg@DKFCF_@Gk@?k@FYPc@XQJY?UDK@iAFk@NBREND@QJ?HQBYPQTi@CmABSAs@D_@HMAi@FQLgACQKSPm@@Y
Mo@]iAB[Kc@AiAWwAFm@AOOa@CUQEUQk@oAKa@?SOWW_AHc@Ce@@QRq@`@i@Nc@@aAWaAAa@PgARS!MO oiCwdU?AB@?C?@@C@?A@@@@??@?@?@E?A@A??
E!MP m~Aen[@EDDL@?BBBFA?JSAGGEI!MQ kyAb{JW@QTOAEIDNYb@DNb@KR_@HTHGAg@L?II!MR y`CriBmA[zDoC`Dt@We@TNFb@nAcAjEc@lLfB
!MR,SN i{ArkA[d@UDOZ?RIJK@ALEDCAAIQP[FBVUDEL@JQAKJIAKFI?a@V?JICFd@EHIA?BLTMFGNUBe@l@CJE@AJG?ELDNArAIJJLGLD@FEBFDv@EHJJ
?PFJGl@B\INDL?LJJl@JFLjAN!MS sgBlcKIDCAADPDFA@MK?!MT i_F}yAFCHFCTKLQDCKBD@SLS!MU p}BehJq@TCNj@f@h@FDHLMEy@m@W!MV oYujM
@?H@BDCNAOIG!MW,MZ hgAoyE@bA\BRF~@f@H@`B[|AK`@?^QDk@b@k@vAkAVKlAaAl@A@Gv@Vp@KzBHLRD^DBILBLXTPATFLRPG@IJK\EBBLBFG\B?^CJ
MDUQS@CVMPi@b@GNe@XEPOFYAa@`@SCKQOKa@Ac@_@o@BOEw@LKAKBe@^Hl@JJCXHVGNDFN@?DQFY^]PMJS@IN!MW,MZ ~iAywEFMLD@FGDOE!MW,MZ zi
A_wE@MDAHDKLEC!MW,TZ hgAoyEM?WLIPBDIDCCOHSROBUK_@Ea@JGFKAMBWCg@LICQJc@\I@i@n@ELLJT?JF[b@DNCPDVYZBXCLUXDH!MW,ZM pvAonEQ
JXZGDMAAFULGTE?GIKFCPEBEC?GGQKAEIGC[IKKODg@GOJM@_@OEGBCCIFGQQ?Qa@c@C?CLBNADYHKHo@KI@OAc@@EPICQ?CABEI?i@WYPWBEHKQAUGMKE
Y[K?EH]PU?a@l@_@MMDSVO@IDANLBGF@HY?CJM@!MX }yAp_QoIxJCz@p@_BsAvD\b@Cm@PKjBxI_A|FsBhEkCfMmCxD{@pGwBzB}AhEuElCa@{Ae@z@eC
gAgBxAgC`@mNxNNaAeB~E?[s@[TpAXQQp@iABu@cAyAlABz@mAd@c@lBsBAMvBmErEsItDiB@yCbK|@q@jBRdFeApHoIrBOxCcDfBa@}@Lb@y@vDq@rD}B
|BMZq@m@YzCwCpABr@dBaC|@uFbJmFP{CnEm@Mn@`BiErGYkCt@k@K]o@`AYo@aBDwFdIoEfA_@v@}CpAQ[iCfB!MX iaDb~QrLfClFLnEqBx@Ru@IoBpA
`H}B`KaG@eCpBoCyA}I^Ie@DIy@l@wDk@}@]l@]a@Zt@aBsCyBy@}E]mBwJZmFWWDt@MiAvA{@zDhC`A?THYGIFx@r@PaAt@t@Ak@~EjAeCf@lAr@!MX y
wClyTNKLB[^MZA]@CFCBM!MX {{C|rTHGDSJ?NIBJEACLSFCDM?!MX {xCr{TNGCFQNEGKBINFBGF_Ba@l@HLCHFHCBD^QJB@G!MX cpD|nUf@EDDNA?HK
H@N]WY@CGFC!MX wrDx|Ts@QWLUALf@h@DPPVy@!MX stDbbU@GL@}@lAWPYCAKPUNILBDg@j@E!MX u_Cd}OTHj@f@[BUIKKBMGQ!MX ytD`bVLER@HJY
@MJK@KS@AFDHG!MX,US iaDb~Q@XDB@JL??NGBCLWZATCD?h@BJE@AZENIF?FEAEJ@FITBLY\?PIj@KCIDAFy@PYZI@IJ]EIBILWIK@ADQ@KNBFEB?FKFK
POJIAGHE?EJYLKXGBGLI?]NEGEJKBEHOFWFQPg@HIPQFWh@ODM`@QBBNIACJUH@FCBBLEACBD@@LEb@@z@Qh@DHNF?TBDABDVx@\N?DFNBDGHXJDJNJB?b
@E@AD@HW^CVKRG@C\IXe@h@@LYb@[H]TWBYCk@`@Q@ULAHKDWd@?HIT]f@MDUb@e@d@Up@o@\GLCdJxAA?nPiFxVICG?WOb@`N!MY _Ys~UMJGKBQHEBOB
A!MY _Yy}Us@Qd@_AYsBgBrAm@kEm@We@lCw@f@VpAiAKd@lBsBs@e@tAgA\rA`AuAL`HrD\zAbAa@^pA!MY _LilTlAw@UoAdAeAWUf@eACQJUCGi@hAM
s@[`@mAw@@f@u@GLu@aAH_@m@_AkG_HeE!MY cf@}|RxC_EfCsAxJ@rBeB`EaAw@|@f@Gb@`B{H|LsAAqEpCeASqA|@oGl@!MY q]smUACCCB?NA!MY }M
iwTDFMJeAA@ELE|@E!MY aa@}qRDE^HATe@?BEEKBG!MY wf@koRDCFHEFJRQ@AJO@BWIMNMD@!MY {l@i{UCODEXBDVLLc@?KS!MY,TH cf@}|R`@@TXV
BVTILBJQFILV|@TFHPOJCJKDUIGK]AGFKGK@@JEHDJ?Na@BINE?HRM^ANGJ[L?PX?XF!MZ l`Aw{Fj@i@|Bz@`H{@d@n@Be@|HEUi@lEr@hHhHh@hEbDzE
YP?J`@]pCpB`@lBvCpC\p@s@p@CNn@m@nCTtAyAnHu@}@_@pCKxCt@rA_@bBlA`EdMpAfA|@gAi@UxCJ!MZ,SZ faDufEHWD@TCXFXCPIbA?!MZ,TZ hgA
oyE@{A?ODEA?@IGOIGE?CKKMBUDEF?@IL]VECy@HKAOIUSOBQEWLGFMDYCMDG@QIEE]Ua@M?YIIMEa@DK?QNQH[Y_@CUQ[Em@DO?Ic@o@Is@Yq@m@w@GSM
I!MZ,ZA ~jCqbEvCq@z@@XUt@WLQl@Cr@W|D?TB^E`@P\G!MZ,ZA vfDugEBo@AkB!MZ,ZM pvAonEdBrHTp@ZtBf@bB@Tp@IVSXELBNG@@!MZ,ZW ~jCq
bES[iEcEBGWNCAGFe@]cA@GE?[ECWM[Ua@GAGKC?KS@]EGLO?ABFLCHa@AC?CLSAOKg@EKH?TMBEGQDGSCUOC]HMYK@KIQPOEi@HECU?GIa@CG@EJI@]OI
HYBm@VQQa@IDN?^CDQD]jACjAOFY^K|@[ZC\JVKX?zAgA?!NA pqDafBmBrCkCxAcSfDuHIgXnN{Fr@!NA,ZA pqDafBGUMMDEAGUKSDAIG@AIGBAIO?CE
@EGYLSTABC?[VIH?LNPIDITBCc@NIAWD_@Vs@C[BQKeADg@JKDUOa@QHIECCBIEWc@UIs@IMAO}U?!NA,ZM fmBcqC_@gDAa@Jc@EKAIFk@JSAGD@DKFAB
CACFCJS!NC |dC{y_@d@@DZIH?NKE_@N@QIQHBJGCY!NC lbCmu_@DEVLYt@[RASQMG\ICI]FQb@BHUPG!NC `jC}r_@cExGeBnAgCtF|F_EjB}ErAkAP_
B]U!NE,NG chAoUKMOJM@OISDc@Eq@@m@y@q@_@m@Eo@ACWc@g@SiAFUA{@EMQMC]n@{BGQBM^i@b@_@d@UX_@?YWY@e@k@iACKHy@P]Z]@WZ]Ls@HaCCI
i@c@IMMGSe@YmBByCTqAXi@BKEOFMAEFa@OEEIMAMMDGUUBEEBKOEDASIUDMECDAEOOEOM@w@!NE,TD wnCs|AhEe@bBAPWxA}@JLP?HENS`A{@vAl@rQt
@hFzEpCjB`@LX?@HLLPCLb@FDrC_@!NF jtD{x_@@C@@FBCB@BE@EA?BACBI!NG c]ut@a@pAvAWHvBi@\h@t@s@h@~@By@PfAA{Ap@|A]q@Xt@H?N[@CH
h@v@i@Dl@XsB|BaBZGo@_@KFvAQ}@GjAw@_@Zp@uB|BI`EEJa@{An@bF!NG a[ml@?KNDDVCFYQFG!NG,TD stAatAzByA!NI kcAbjOaA`@eAk@uDVw@i
@rANE_@gENyDiAyAl@g@y@!NI kcA`jO?A?A!NI gdArvOgC~CwAt@oCvD_@U^[KY!NL ykI}k@g@fAFhDvAtF|Bn@fB`ChAsASdDb@aD!NL c`I}SGe@N
y@EYGCH[AS!NL abIgXFKDZO\BFANG?CW@]HO!NL {jIq]ECIBAFTVHBDC?MSU?B!NO isLw_E\lGq@q@HjAUaA[rEa@iNs@vEKeAUp@J|CYQSbAXbBf@^
H_@P|@r@DLPBJAJM_@o@@[c@F`Bk@yAP`CgAsD_@rDb@fB\cBLfBZ_@Bz@RYTtBw@]A~@QeAi@NjDrGAx@gAeAEl@mAiDQbGd@E?lA^}Ap@pFv@`ALgALh
@g@|@F\LtBa@iCU~GT~@PqDNz@@}@Nf@f@e@u@`Df@TJjCr@iAOhA~@hBcAuAgALp@`BVy@d@rBoAq@b@fDHy@Pn@ZwAVIaA|BRnA^oBHdBk@bAj@`@P_@
p@nC@oAJfAFu@FGAlBRyA\rFCyEZ_ACzB`@a@LPg@f@BtDLeA\m@c@fBDb@h@uBL~Af@u@m@vAk@Jh@jCB{CVf@?jDNl@NeARv@McA]q@`@qAEjBRVFy@H
l@EcCPhA`@a@BFg@l@?vBSm@P`AFQ?m@h@nCMgDZqBEbFBPBi@FEF~AB}@F@RlEXyANvCL_AP|@Ks@Ae@BGZhAKlAHe@\V@aBX`BUkBGoBt@dHCiAj@[Mb
Bb@VTm@FtAZsAl@hBOgCvAjIGuAb@vAk@aCC[Da@l@bDTkAt@hBu@v@\|@Na@IdAJa@nAlCBs@`@`C?mBNz@f@c@o@yDY]H`B{@qCPg@XnARgAn@~CPq@X
vESYi@r@\lBTw@GvCXd@N{APxCz@iBy@xBRh@Ju@REXgAJA]nA[LKfDRfARcANt@KqCP~@OmCPOJpCJgALn@M`GNsAAj@Hh@EmBRe@HBDaAJYElA`@_@eA
~AJ|@l@c@HHs@j@ZjA`@wAW`G^_AVn@Gu@BiBDl@JuCIOCWB[ZvDa@dB^nA^wANp@@kBFOAzBHl@JgCT|@QVPp@Zo@QiDPmAy@u@b@ZJuCo@HQ}@f@r@Jk
AZhCZ_@PH_AdB`@n@GjGn@UScADMRz@\e@Q\Qz@@Hl@y@K}@Y]FMx@RNdBj@u@o@k@CUl@f@Iq@j@H_BwAGyDXzAz@XcAWHx@`@v@Nk@t@~B@_Cx@xEt@}
@MeAKh@Y_@JcADr@PESm@e@[Pq@b@bBJsAp@rB^]QYI}A\pBJa@g@fC`BSv@oF\~@B{BTZYmFkDoH[b@JyCo@g@sAx@b@_A}@JKi@hCIl@kC!NO siLuvA
?YNXBr@FO?XHBITNJELQYDTGICHG[AVI[B]Me@HEBF@K!NO akL_{A?a@GSCAG`ADLLW!NO sqJ_`@FGPBDPKFM?CKGJGGGBNQD?!NO otJe`@HEDH?BCG
IB@RLFAKBBHABHIDI?MMCLBDCBIE?IGH?IT_@!NO cuJia@JAFTADCG?PWJGICBAIFQNM!NO mvJcb@?GL@FFFEBXKD?LGHAQGAC_@!NO ewJ{^I?IH?EE
AWT?DTCBMBB?NDAFME?JG?G!NO yyJqb@M?ANJFNp@Tc@?UGMYA!NO k}J_^NEFRGDHJS@AGDCACKD@EHEE?AEA@@G!NO yaKm]AOHu@DRCCC@HNDXEHCK
AXIM!NO gdK{b@?KL@BP?\GH?UAPCGABCCA[BG!NO _eKmd@DADOPt@EGOHECGSDM!NO ciKwn@HMJb@I^CMCBACAFAQ@@FQE@EIGB@KH@!NO gjKuq@NO
B`@GPKc@!NO ijK_t@HQB?Bf@MTIE@KFIG?CEFI!NO {jKmp@?QEd@GDKy@NUJP@TCL!NO ilKcx@@GXfCGj@QYA}@E`@Go@Cc@LCB]!NO }lKcs@CoAGQ
KFEC@LFJ?KN|ABM!NO orKqeAB[DCFDGZ?RIHAQED@TCFGIF[HK!NO stKgdAB?BD@G@@ASGQK`@Rt@Iq@!NO _vKkkA@QH\Cb@AMEAAKADGAEMHSFH
!NO }wKylADKNz@FGJf@OMAFIGCQCHMa@CBBTSKJ[NI!NO oyK_jAC?ALBTLJD_@GIG@AG!NO o{KknACS?SNv@L\?FEI@TSWE[?CHDEO!NO {{KimAGYA
LCE?LEKI@AFHX@[Nl@AQLZGo@!NO sbLcxAEA?BJNCT@?FLBUDIDA?EEEIDKM!NO shLqpA@UDJ@G@BBLAKPAEZDBBQFFLj@m@e@ISAD!NO yhL_rAEIDU
VLCHFNIBDHG?GMDQEAGJ!NO ejLm|ASk@Bt@NVKGCJHHIJBTFI?h@JW?f@HE@N@UF^H?MqAWUBILDQo@AD!NO akLseBBIBRFEDv@CDEO?HQSA[FK!NO c
mLqiBHSD`AECQ_@FI!NO umLqjBDABK?HMXBBV[Ok@IV@T!NO olLifB`@D@lA^`@WLf@p@Iz@Wy@GJPT\dA?Re@iASZIqASd@@u@Mp@Ic@EPSQAu@j@\C
m@Xj@RDUcAMHEc@QTAc@KDN}@RD!NO anLqfBBEH@@TOj@EIF_@AS!NO clL}xAHYS_@F]Ge@GICF@WJCNfAFq@Q_AKAMVIUDZQKBTCIS^HLZ]ETJFOJTF
?j@MJP@MRHNBSN\!NO smL{_BKMIFC_AWm@[M?`@Xd@Hj@\ZN?CM!NO _qL}oBNCTh@JUAfBd@bAAPKMAbAUoA@t@EBAi@EKGn@Ak@Of@GqBCr@IHBg@KH
N}@[b@Pe@Q?@g@ZDMUBULTAY!NO msLwuBLKNt@NIDLFrBKd@IoA?TMN@sAEv@MEHWI]PABSQEUTJ_A!NO otL_bCA[Lh@ANIHGG?KFS!NO stLsyBDK`@
|@Dp@_@lA?]CIIP?m@AIIJC]BUHDFSM]FO!NO auL}`CDBB`@M@HNGVQIGWAa@DQPHDC!NO muL{{BFa@H`@Af@WPK\G[V[GMJQ!NO kvLgnCHSGpBGNEI
DOID@YEMJGIIJM?YDF!NO swLyrCELO@Ab@N]Al@LDKBANDGBf@HVFG?PLe@MQTHB[[iAOK!NO qxLmuCKP@\I@?TJLBILHP_@AYSg@EJ!NO uwLakCOgC
GD?QKA@UWi@MZP@Er@BFH]Nh@KHEf@RUHTWb@@^NGC|ABWFDCy@Zb@M[DW!NO ozLmuC?c@Hh@IXCYC\?KCDAGDs@@T@F@C@B!NO _{LkbD@OH\HfBIXG[
At@GK?FE_@Hq@Q`@EWB[H?Ck@LZ@MF?Gc@!NO wsLk`CCC?ZHHD?DOESCAGB!NO msLszD?QHf@CJFH?POWEBGEB]JE!NO otLyzBDITZBx@QWMs@!NO u
tLssB?EDBBEQw@GPHNGDCJPJ!NO wuLgwBL@@JE`@CK@GE?AGGHAO?GHE!NO y{Lvp@ZHLxB\hA?PKF[wB[e@CiA!NO,RU mnL}sDCa@ISc@UCIMqBMa@M
EIOIBCPAURw@Bq@C[GEQ?EHUF!NO,SE onL{_CBfBTo@TCZVVv@Jy@Xv@_@xD@nAMf@Fv@XBf@IFBd@p@[vBLRZvAt@d@R^Bl@PLj@}@\B^jAx@hATn@\I
L?VtABdB`AURPn@HZ?NX^LbBdCT{Ar@KF@^d@OpCDp@Rz@z@lAJVXIb@l@x@m@PXb@MZLz@k@JAdB^Zs@De@f@w@VHPRPF?d@Hr@p@YPS`@YPBRRREN@LJ
\|@?f@DPD@HKN?HLH^HAx@Yz@VHDDH?XADQ@!NR `Bkr_@@CB?DB?BE@C?AE!NU puBpd`@?CRIJP?JEAADOCGE?I!NZ fgIy``@DAHJ?LKT@QKECIHS?F
!NZ h{H}m_@EMG@?d@DCTFL\FFJAEEBQKD@KG@FGFBEIHYEACHGEITCU?LGIGD?I!NZ lqGlma@[SGWEpAJJ?\JJCi@FMNIRZRKO{@SR@JQFIOIV@a@NFJ
C!NZ `eHgz_@DKTfAIZLZ?UHJ@\UUS?EUWMi@B?c@^i@F`@LF?s@ND!NZ b|G}p_@HGJ@@FCBBDODJTOKC[!NZ t~Fc}`@EC?BG?DMIFKCBCEA@CHAEI?D
MIN?NFJTADA?!NZ nmGuv`@fAL@kAf@EUdCjBtEbI|CCk@dCvELfGg@@s@zCJdDw@e@\`Am@WZt@e@CEoAOYBp@m@w@PbA[o@WV^kA]^Cs@c@z@y@kA\Wg
@He@y@Rc@e@P}AiB}AmGqCcFuEyBgAwBgBGgAaBEo@B_@XbA\gAdBOqAqDjAj@SgA@l@k@SFaAb@TPv@KmAj@v@rAa@zGdH!NZ vaFcha@DEFHG@@FG@KX
C?BGIAGHAKI@?GHGB@FOJDFG!NZ pvF}pa@Ja@|Ar@|EpDhApCoAdALv@{BiBkBGeDzG_BeDuEmAiCrAb@c@[i@MxAsB~@j@q@{@GBZIJSq@MvAi@b@GII
FPDlA_AHVeDdCs@q@h@x@}EdC?kAX`@|AgAi@a@b@C^eCl@Ca@g@~Bs@Yp@X@dBiBnBf@DoB|@iAwCr@Bc@p@SGk@^ZrC{ASl@TKlAaF_BkDZoBhDp@`@h
AnBBg@bBx@|Ar@A!OM {aDo}Ig@YH??e@APa@ID[PRVOC\L[JPPM~@`@!OM c{Ck_JlEyCpAaIbEwCH{@t@@jJ`GB~@i@AdAdA|FFn@hE`DxARtDdDrA?|
DhAdE!OM }_CeoJVGLT^HTZg@?OWq@[L?!OM,SA wuB{cIgEwQkKcCoCxA!OM,YE _gByjI}Bx@ENsIrC!PA {z@`cOjAoAf@LJ{Ao@RnAsBqBmHs@_@Fc
C`AyDrBeC!PA eq@beOu@QG}Bb@CEqAfBaAJg@{@a@jCc@GuAu@yAkC~AgAkCkAg@EyAQ?IMCM^Tj@_BpAe@e@A`@a@c@UtAmAw@lAdA|@bDkB!PA gm@j
}N@GHEA^[XSKEMC@TQNHHK!PA }s@`lNB@C@DJPCFBPMKBEC@GGEK@MH!PE rqB|vL}HnKoGhPmF|EgDIaG|DsAFgAvAeRjGgHhEmC`FkAu@wAbAe@[cAv
@kAIuD}D!PF hnBpnZOSGAADLXRJ@IIK!PF xmBjc\LELFEPWLFRCXe@HIUBYd@QBW!PF z{@vbZ?EJN?^H@CNKDO]HO?S!PF bv@hjZFEF?CFFBAFFJCH
UDEAAE@e@DB!PG fOapZrFcUjEaG~BFfB}IhCcAJpDlCm@tB_EhEwAGoC|ANd@cDX~@f@Wh@kEN|Ar@y@Z~AgAzAo@tKeDdDo@QCjAyDbBsBzHz@@e@f@d
@RgAnBhB}@MvBbAq@BtDLh@_@X?ZHLEg@b@SRaCz@{@l@D`AnCk@lI!PG lgA_`]BADh@EACPG@@RKABPIEGPUBf@aBLK!PG |eAgc]FCDDCHBLE@D@@DG
PEECBDWKH?YFK!PG d}@{o\EMHIl@LSt@UEGHHD]JMPO?n@y@F@HI@IQG!PG h{@om\ChAOOc@NEOR_@AYj@YJPIAAH!PG py@yj\RDBCDHOZOJK?QSHUT
I!PG bx@g{\H@?JLGEDBXMLN?OR@KI?MRCXEEIHTDQDIKJM?u@Zi@!PG xu@mo\JESR]OKVQKAMPBFEF?b@D!PG ~t@q`[FGHBGBQf@c@l@?GHIJg@T[
!PG ps@__[L]?SUFAl@@BFG!PG `b@i|[ZCTNM@ER]TS?COVg@!PG |_@aw[PEJBBJCJSPOAIQNS!PG h[oo[JILAHBHRGHM@UOAG!PG fZqw\k@j@d@l@
]rAnC[?|@tBxAJvCkBHdBf@OfHn@R~AoCT{G}@mCuAw@M_C_BXG_AsBW!PG lRay\DCNDQRI@GG@OJ?!PG ~Ya|\aAb@a@jAqBfBkAdD}@pAZOLXJaArCo
FtBoAlA?z@i@iBm@!PG xNmk\XBBr@k@l@Qq@Ri@JI!PG jKmx[N??ZXN?r@Op@LEH^OHGSUFGO?yAP}@QFBI!PG dH{f\TI@HGJD@SVI@OG?GNSFC
!PG nh@qm]\?Pl@_@hAe@^i@GiAxAgBJVgAxEmD!PG v_@af]e@HGJXNCGVBj@MEKe@G!PH mj@eqWJ@IDUDCHYIJKd@A!PH em@m_W@CKJFDEHHFJADC?
CKSGA!PH sl@avWdBl@U`@zBEsEdANb@tBx@|B_A|A`AgBVl@x@gAvCyBl@qBw@qAlB@r@tA@iA|@v@z@}@f@fD|AYp@wDeAc@kCoByAt@wA`B^q@mBoAc
@TcAeBKb@{@s@SL}@_DJdBwCzAYn@n@V{@lF_@!PH i}@cnWF?@DWLEHKBGAHQ\M!PH ggAwiWDEFBBZi@VAa@XO!PH _rBk{VbC^`CmAhD`A~@|B`Cb@|
FmBPy@s@Lc@gBp@gAjAMkAk@~@yB`@pAjAaA`@T?uAfBXy@r@Yo@InCwAZeB|B|CI_DlDhAvAQlAk@@Xl@mAN_BiAq@dAtA?@d@aEdByDP|@cAWs@uGL{D
o@[kB`AkBQaC!PH }_@qnV^DQFBDGDJB?LNNBXM?Yu@QS@CLA?E!PH mh@k{VDGDRVHHl@k@\Ws@Tm@!PH gq@wzUEBFNEBZ?VIMOa@@!PH ox@{jWFEJ@
BDIRIDGAEKHM!PH ix@cdWBCBBDLALOPSa@JKDBDC!PH m|@qsWFADJCNDASNAGGD_@Q^MFDDK!PH s|@miWa@EWfAn@`A\PZ[@eA_@i@DSWH!PH }|@wp
WFBCFWNIGEBDNIBSA@EWBAGI?@IQEJG\FNIh@@HG!PH gaAulVDKFD@FGDN?BVO@?DSQFU!PH abA}}VPEXHLJ@FE?FHOJIMK@]YDG!PH ubAicW~DpAxB
_@j@x@_D|Bs@}AsAJmAc@Ou@^}@!PH qbAgfW}AA|C`AfB`AnBJ[]eBa@}@gAwAE!PH }`A}jV`B|AXtAr@@~AlAhDjFoC}Aw@}AsEmDUw@uAJh@q@u@\s
Ac@jB?`Aa@!PH o_A}mWXVe@^fAGYp@eC?c@^XTKTyBRn@aAQeA~BE\c@v@O!PH wfAy`Wz@FjAlAhA|CuF_@Ur@WIjAoCSi@`@M_@s@VA!PH iiAcmVDK
@DD@DGNDHNM@BCMC?La@N@GGEHG@M@DBC!PH ejAeoVDB@PGRJDGTg@RFHUM@FIAh@}@UEPEHOJBAE!PH mlAy}VQJA\DJHADORSGKMC!PH udAupWXIYT
JnAg@p@k@`@q@i@cAlB}Ah@LeE~@u@pBLn@a@^NJ]!PH whAifWL?g@|@y@p@z@`A{@YALgAAFYTDOS`AgAK?FSn@_@GHh@I!PH enAgzVFG?DrAPFC@FJ
@OHKGKNG?SM]AOW!PH klAudWF?w@h@MERWh@K!PH koAoaWFAXQ{@~@EPQDGIBId@WFSFC!PH knAqvVpAXFx@uDxAaAbAHoD`AeApAB!PH {rAczVJC^
T]f@k@IHIEQPWFB!PH utAsnVBEBDMJGPGDGAJ]HEF@!PH uuAshWGTc@P@Nr@@\RJCP[OKFOSEAIg@A!PH cwAczVHMFAYh@OFAEX[!PH y|AqyVDIAHJ
?DFb@INNEDQCYHKJKAGADIEG@OD?!PH wwBqvVFCBHGROHCIBMAILA!PH qd@suVJGPXOJHz@MJ[a@F[JGA_@!PK _tCciLIjCkDj@QxBcAQyAfA^x@Oq@
\_@l@nJw@hBvAzMe@^!PL ksIqyBNpDiA|@JcA]tABtAnD~U!PL snIcxAIE\{@IEINMOOAFFS^PRKX!PL,RU wrIimCBLSzQCL!PL,SK uqH{kCC\GHAV
EBE^ADMBIJITDJILEPB`@G`@HLCVBFFG@HJRGZMP?NDLERBBARHFDZZPKTFT?LE@IKCDS@AZG?ALUHGHLVBTLBHL?b@S?CX!PL,UA uqH{kCCCHO?WHSCA
ODOX@DWKSBGFUF[YEKs@u@eAkBKGE{@QEISa@DCHG?AJE@EE?[CAO^MLI@KHEAMVMHAHG@KMIHEAGH!PM cdHt~IDED@HVIDMM[JK@EE?EBDDAFUJD?LBG
L??G!PN ~vC`aX@EFAD?@@GFE@CC!PR eqBdyKWASvCEnC^`@^Wr@HE{F{@}@!PS kdEovEZXX\!PT mgFhm@`@|HmCq@uCd@H[@e@]^\zAq@B@[Wa@_Aa
@lAbA?jAeCOg@_AkFgBTb@gG?!PT ckE`hBS[Op@D\KTJLRUJ_@Aa@!PT skFn|CFKLBFdAEd@U^KC?OJMB[EeA!PT ioFtnDFMDf@EJ?^MPI?Cc@Rs@
!PT gpFxqDHA@FBC@TQTAMGIHU!PT gpFhmDHY@NId@K\UZ^uA!PT ypF|gDI@KR?^FPNGFW@[KK!PT }uF`bEDMJAJH?LGDG?MCAK@@!PW go@qhYXA\J
J?BLUFCGGBMIEOSB@E!QA uyCq|HiDBLUyAOc@u@v@aAfATjA]zAb@Hj@!QA,SA uyCq|HTMLS@WMW!RE zbCu{IJKb@FDl@Sl@o@VWKGy@l@i@!RO syG
kxDnARXnBw@UDn@`@OV`@MWBMBCHl@^?]_@z@v@rBJ!RO,RS msGylCO@GXYLCAAKKEDWCKCAILCTMTAHHX^TBJMNQJGXBRARQNAb@GJECEc@GBETGJEMK
CEIE?INE`@MR@HGT]h@IEOH[GCBDF?F]VQj@YT!RO,UA syGkxDIAOBGNGZATBPRr@FFGZD?BDDG@PQjASFGP!RO,UA slHkeDH~@VDRRPtD^b@Db@QPGX
MHEPAXHb@Kj@D\KNCj@FRCRQXCPPNDJCNF?@F!RU keH{mFEi@SWKs@\`A]yB`@{@x@bEb@a@EfD`CcDQlAz@Xo@KF^jAbAbAYJ`Cg@p@HVJFHy@PjAvDs
LnDuF!RU y|GwyEtA_Ba@eAVaDv@f@GxDlCdJc@dAGg@cBDy@rEyAqFs@J!RU q`HurHn@vBVW^D_@`@fApC_@r@h@Q_@\EVb@e@jAf@bChC~@qBtAq@t@
RgA[?_@hDn@hF_F!RU ixI}cCJPp@IFr@KvA}@{A!RU oxIwaCz@vABbBLJVGRJh@x@!RU wrJcnD_AMXy@aA{CDyEqAdIc@b@Rs@w@@d@nD!RU isLw_E
f@aBc@yCc@Vl@cFPdFXiBRr@KgDb@t@YmC^v@J{@X~AXFUGGiAo@y@^aMjHu^tAMXw@|@h@fBzEn@pHaBlXm@bAQnE]z@QYKlB@hBbBeHNrAIgANw@GdAH
p@R_DTtArAsH`@WOv@fA@JjA`CmCb@t@xC{Om@}By@HOrDiBfCq@qB`AsGd@bAa@oAv@}KiExCcEiNR{Ed@mA\nAHK]aB`AcAoANqA{AUf@[_@gAtCoAiA
_A?Ku@yBxE^cMjA}D|@a@PlGfAvAjB_FEqBTd@WiFqCu@G{Fy@fBLkBoCaRPXB}@Pj@Fs@YaA_@nAcAuHEgCP`EJwAd@|@p@k@ZpCRcImAoB?cKwAuHn@k
BZfAf@ENsBYy@k@\k@gFeCdDy@}C~@_Sp@mD@`@ZFWw@pAsKdCoFyCyDCvCcAtAm@OGdGsAODs@Ye@Un@kBo@A~B}@g@Bt@{ByI}FgEDyLh@_GtAE~CtEz
BoEtALZ`AxAq@d@d@lCOfA_EVUp@nBfBCLhBjCdDExAx@w@ZpDWlAOkAGGI|IlAyDb@sLiAmAmAwG{@EmAeD{A?o@nAkA{@i@eKzAuCl@`@Jg@~@HVl@n@
yBCoGc@vHkAI[}B_CfBaA`ILfMq@[aAjAwD_DwCbGmAeB_AcH{AMk@|@p@_EL\l@c@`A`BnAw@`@t@z@iISaCt@iDG}BKMPdC[Wi@v@}@pKcAt@[oD`@uF
SWYn@?xB{@_F`AqMDf@dA}EEmH|@f@ZzCbB]h@bAhAu@iAd@uAsCn@o@rBbBT}As@^]cD}B`CgBcB{A|Ge@Au@jHsAUi@rBGaAU|@a@uAM`@{@ah@lA`G\
G`A}DwAzDa@gGw@cB{A|I?mG_@nCIo@OnEc@eAh@mDQf@o@}BIj@G{BYxCJyDqAcGLyA[q@KeISW?eCUkFQyBEhGOiFO|@FuNf@zBD_@UwDRf@oAwMj@yD
t@b@aA{@kApETmTa@pGk@eAShAgBsFeAyLhAoKv@lL`@_TpAvEq@e\x@}EXhA?wDRp@RgAPx@MqC[hAAaApAk@@qA|@`AWKClBEM[rB?j@vAsGrCdKfAxL
@sAbC|JBvDhD~KQuKm@vDyBs\OtGm@aBGoHLbAt@iFOsBg@RfAsBb@z@TiAjA@RhAXKN_AHuBk@xD_@kAu@CS_B]pBi@cKV_RRmB@hBn@Nv@iGXyQUrA@w
Du@wAi@xAEg@k@H]iEnAkF]qCb@X\qA_A_BfB}Mn@dGPuFF^A`Gh@mGl@{@R~@?q@JnBgAzFhC{FMq@i@Zz@cBJnCTuAzAkATcFn@u@_BeFIp@gC{CCeAN
u@NzBl@uA~@oHk@[[aDReFnAoEg@mBMhBe@u@TaKg@z@e@OQ|As@kDG|Eq@yAQyH}@jAlBge@LbPR}@OaCIsJxA~Du@kAUrC|@g@IfDZq@L`AP?UeFkBgF
b@aNr@{Ah@vFd@oJv@zBSsHx@mBFzAd@kD}@gTt@sSfBiDb@nADk@bAZb@wF|AHX{AxAvBmAuCqA\a@w@u@qMt@{Pw@uDn@yAz@G^wEz@s@DgEUb@c@mCm
BlBCxA]uAkATfA_PKw@Sf@HyPtDeWlW?~A~GQg@G`FgAhCB|Bn@eE[xFt@`Im@gIh@cANt@FFH?m@sGdAFh@qCm@CnAmALh@Es@jAWH`B?wAb@@i@Ov@m@
Ef@d@sB\\lA_A`A`By@~Im@]K|Af@JNcAfFl[Vo@jDfNV[pAlAmCrEf@tLvBxCO\uBu@fApG\i@f@hA_AdAr@z@K\Q_@IpBJ_@tAxBt@YJn@\e@IjA^e@~
@bCnBrAnAgAw@cAr@_CfAhBtBBD{AlBY`@~@k@`Bu@oBGR^xBTc@f@hBfBz@|CiAp@pAEbEfAhCfBl@^[C`@rAu@c@l@lA~E[t@Xi@xDfA|EbImIlABa@u
AbAsMnBkGoAaDqE{@p@MoCk@a@LkC_IoLaCwGk@G{AiJWr@eAkBQv@o@y@sBQg@oHm@nFTpEzCrAZeACtDzE|L{Aq@T~Bc@g@Yj@}@eBmAKx@xCu@zAt@`
L|D~EdDpIz@]Tl@GcD~@m@XbFe@fCbA|A_@jBl@hEu@r@UuFmAvD`@zBcAvGXbA`@a@?|An@e@m@dN~@xASl@c@[?zKnAnJtCfGtAn@nDvJhA`B`@Q~H`R
p@sBOuEnDFOqAe@SUl@a@gCf@tA\mBvAfB[aDaAuAdBfACk@eBaAw@X?aFfEgI|@j@W~Ar@mBtAXr@uAhDlDzCp@xAq@h@t@x@[~EjAdCvDdItFfJtLjDl
C`DhK_@hDyAGl@rAo@WEl@|CvBUnBXi@l@`@!RU uuK~cb@mW?l@gF^gAHj@VgC^HOiAk@fClCkNf@x@JiB[`AOe@\mB^[Zn@JyBr@\|@k@Jv@ZiBp@Be@
wAp@Ck@}@YpBSaAy@RSrBK_ENsBAf@l@DU{DU|BP}F|BiGPn@^eEh@`Er@Cm@lDfAsAm@jJj@yCn@RAdB`@{B~@vEGeAn@^\uCObC`@KNx@Ir@_@Ua@\j@
CLp@oAhEa@?XvCm@xA]W{@z@CbNo@GcAnBF{@iAg@h@|@o@hALr@d@a@EvAfANx@eBzArC!RU a{L_db@aB?z@xEd@x@p@a@MoDc@aA!RU uzL~cb@mB?I
s@HmGz@}Df@`BH|K!RU krIyyZYe@|@y@p@^fEeBhBn@bDS@m@nFcAlIaEyBjC[~CNqAd@bClGzArE{BW}@zA]bAf@iBJ_@tCbDhB_Cv@}GkA_D`AsMqA_
CrBqBHkCy@eA^_@}A\k@]m@Yd@I{@@f@q@UeAtA?q@!RU ctKns`@Lg@LtB]a@@k@!RU __LeuLMNAIMDIdBLSU`@?bAHYC_@X_@HDT_AOo@!RU ckLs_I
@g@D`ADLH|@IOM{@?Y!RU mnLip^RCFRUIQ`Ao@GQRGCQw@PCHRTOJHh@a@!RU uqLcq^MDCTFD@JXGHLGs@S?!RU qiMy|LCCA@CPLTJ??MGYG@!RU e`
Mg`IpAwAa@mCn@aA_@oBPd@\_@Oa@MiAf@bBZ}CDrCn@g@GVBv@Lo@\uFc@r@v@aCg@o@h@}Ea@|@\{E[nBEsDiBpHeCnDu@cAo@RAdAk@eD[|ACsCYvBI
wCKpBKyCSZg@lHh@`IVf@Ps@Hn@Lo@^fEJg@AuADi@@|AFeAVrAXe@~AdH!RU qjMe{WDm@@wAIhA@z@!RU qkM_~OAEJnAHTAgAAGIAEM!RU qzMg~QCa
@Rv@@dAEIKqA!RU s{MopQAGCPD^FI@BEx@DNBQAK@y@CIEFCS!RU s{Ms|QB[Jv@EFIAK]CHCCBc@DIFj@JLIU!RU e~MmrQ@KBR?jAADCIAg@GIH]
!RU yqMacJF~G^wCj@pF^{CKfDpAtGFwIdAfGFk@WmIh@aDk@gBk@dB@oDk@rE^mFe@_@_@`CPkD_@oAAj@K@CwAcAjBZ_Ei@L@i@Sf@\eCi@p@HyCa@qA
QvCC}C{@oB}Dyj@uAsC{@~G`AnJ\q@j@|JDxQVb@Fq@TrA?r@UiA@pBxBhP`@o@MhC~@fB[zAZbAX}D\hDTcF!RU qoN}_QB_@Bf@BG@LGzA@y@GU?Y
!RU _qNgqR@UDn@HXADEEG?EGBk@!RU cqG_u[@KHDJf@DDENM?Mq@BE!RU utGmr[CSPJTlA~@bANd@f@DM@?TWDg@_A}AmANeA!RU {zG_a\PCTjBr@h
AEr@pArAXhAa@OHKQ?Ig@WPDUy@y@YkAYDOOb@YEo@q@sAHWJH!RU y_Hqj\Co@pAlBh@jABf@s@m@E[e@i@[}@!RU qeHiv\EMBAdAvABHGPG?C_@}@gA
HB!RU wpHyb]BCD@R^D??PGCKUKCCQ!RU o{Hyn]VCt@t@TjAZRMb@k@BUaBy@g@O]BOTA!RU }|H{p]RIZR?ZKPQCQs@!RU q|H_k]?]K?GFA^FBLM
!RU }sIky_@HIy@xBEHI@Ty@JI\w@!RU owIixYDAPTL?@XGFD\F@CLIEKUSgA!RU cwIy}YB_@rA`Bs@l@Rr@qAcAFkAHGRTKa@!RU guIsp_@N?[^CZk
@v@_@POn@Ke@D}@b@?|@oANA!RU qpJam\BIB?N`@@ZKOGUGG@E!RU ooJid_@KGk@`@j@`DDH?i@jAz@Lf@ROq@gAY_AI{AQK!RU iuKc_FE?ENGCDMQN
?XH\LIB_@LCIW!RU c`LqiGJE@@Gd@GHEMF]!RU goLgqJE@EHACCHQlAR{@LUBMA?!RU upLusECe@Je@?jACHCI!RU }nLmyH]\[|AUzCl@xBjAN`@sB
kAmH!RU qsLab`@P`@`@HBfAs@~Ee@eB`@mF!RU ksLkyJXx@EhCOKQd@I`BLe@@T[~@s@x@FqAU`A]iBbCoH!RU wyLok^FGAr@MI@RGFEUD]LI!RU _|
LqkIK?B\Ov@ASGZBWL_@QTG`@@HHEGd@N~@XmBh@q@CYOPESSK!RU g~L}|YHKPv@MrAD[DLQdAKm@CaBFg@!RU mdMghNJUd@zBEvD{@wCNeC!RU ceMe
dXL[J~@SlBEqC!RU afM_aXKSKqB?m@Jc@JCHh@IpD!RU yeMgpNL^[bDs@uB`@iABHZM!RU }gMarMBWDUCr@VJJMFHa@pBOW?gB!RU ygMsnVE@Il@Fl
AJYFFAeBIE!RU mhMk~MHE@RC|@Kd@BqB!RU uhM}~Lf@K]fAZjHg@e@_@RSeBFwCd@p@O{AVm@!RU }iMu~MGBO~AAPDPFaBJe@!RU ojMiyMGe@@zAHf
@PV@KICI_@HFCoAEDCC!RU giMu_[PSHnAo@fTMoCmA_CGwDjAoGj@K!RU _mMuiWDMH\AVERGQ?JCKAg@DV?Y!RU qmManOEQBjBDEDsAAQGP!RU gnM}
hODUBj@BM@NIrBMiAFaA!RU onMacOJa@HVEt@GDEOAa@!RU gmMsrYNVm@~AIj@SP^cCZq@!RU knMypZWT@|BDX\JXa@Bk@OaB[I!RU uoMstUFCBLA^
C?GECKDW!RU upMmqODKBlAHm@@FEx@EHGg@Aw@!RU gpMycUf@d@\xAk@dGKaBc@_@TcG!RU aqMsuOBSF@@XF?Ad@M^GQ@{@!RU _qM_yOHYBRCZBGH\
Ef@S[@w@!RU eqMmpNACG~@CE@VBBBYDDEXPcAAGC@GM!RU erM}rO?s@D[Ag@CHG?C^HnA@A!RU usM}~OHUJ\Cz@Js@BDEvBITCmAARKCBWBBGqA
!RU cvM_aOHIAp@^DERUFFb@Of@Ss@AGPHAg@ILEOCHEu@JFBE?\Jm@!RU wtMum\t@j@XvG_BrRgAiAl@gAh@eX!RU {vMwpYWk@O~@a@`@d@\TId@ZKs
BKL!RU iyMe`O@]BFEzAGh@FoB!RU wyMogOBCBP?dAEF@tAEXEoAF{B!RU cwMqk[fBpGY~Em@lAaAeBCbCT`ArAuAp@}FEjX`AfBg@tFeBnEAoBGv@e@
]Yj@CeCg@|@UgEYSIgBB\tAaI\DAsBQf@}@[F{Ba@|@~BkX!RU u{M_{QTFENGGGTBRFM@`@B]FNDCUtEMOHk@Ko@Bs@HEOc@FgA!RU w}MwzTAKCH@{@G
SF_@BFHO@JBg@BXFGBH_@xB!RU g~MmyQEO?n@F\AVDLD??sAKO!RU g~MytQCO@SF\?\CPGBASFO?I!RU a~Mg`RB?DWBLCd@ADCOC?GRC_@JE!RU o~M
gd\IYFrBRvA?yC?KK@EM!RU qaNizQLK\dAFnBKu@?nCg@cG!RU _bNqoPLYHLBr@Ad@M`@Qa@DmA!RU ebNk`TE@C`AJVBc@Hr@GgBCBCG!RU acN{zSD
CATHLAb@IGEa@@i@@N!RU ggNc`TMX?l@JzDDeEHKMq@!RU _hNsxSAEANEa@DQIKEz@LX?t@HNDg@I}@!RU ajNyqSo@l@DvBmA~DdAvFaByCWhDd@HFr
EZf@L_C?nCb@PHeA@zCpAbAz@zC{@oa@m@{B!RU _pNadNFtDMNCxAOVXwH!RU qrNehQDc@b@vCF`FIuAW~FMm@[tAXgP!RU urN}_IB_@GbHCcBUyAFs
@HJFe@BF!RU {lNcoRw@dDA_CeBeAo@bHb@b@`@lFeAsDUbBLnOf@pCN}Ar@nJGmEJd@H{@Dx@CyBl@Cb@cBl@iPB^?iKg@yA!RU ksNwwHOQGi@IT?`AL
hAReB!RU awNm{IDsBM{BSrANzE@w@DTB]!RU gvNubHMwCKXWsAToEMz@Ee@G\K~Dn@vOHkFXGOuB!RU axN{cKd@Rh@vECvGk@rAe@}ADyN!RU }wNaj
JFaAMyBOv@PxDBu@!RU uwNwxIIeCSpDJv@BfDDgCH?Bk@EwA!RU qwNabIbAxPPh@T_BRrCi@|IEmHOdBC{BCjDMiJg@aBAnCg@_GBg@FvAIkDLe@T~C@
_H!RU ayNyqND}BNTBnGWo@AwB!RU oyNqmJBIJZ@d@ShBKm@LsB!RU uxNudJJyBOwAc@zHBvBL_DTaA!RU gyNisIDyDv@oIScCq@rIQlGXj@!RU yyN
uyHBYHT@GEgAI?Ci@K^?x@@FDE?\BCBF!RU ezNe{PPfAIlFKTBkI!RU swN}aRBk@HfDZTf@oARl@l@nTa@nI[iF?jJOqFMrCKoDw@cBBxCk@mBk@sNIx
ACgClBiK!RU _|NicJJ}CEyCK`@CdBMTBxCPt@@u@!RU i}NseKElAGiC@DHoELbAK`E!RU q}NmiJKqGGDEUGl@FtFFa@Lr@BS!RU iuHwf]BMPDJN`@C
FRCTYE[WG@IQ!RU wyM}oJEg@BEDJFdBKcA!RU asNmnJPsBMoBSVEv@TrC!RU ssNe{IO}@[HE_@AqD^YHRHMD^ExF!RU gtNwgIDqDSkA[nCX`ENsA
!RU ysN}eJDkBOJGoBK`AIcF[dDAjHP_ADNVETi@!RU }uNgoIKa@CTKCBmA@GB`@Bu@BBFOJb@I`B!RU oyNswJIeACyENRTxBO`EGo@!RU qxNigKS}F
c@m@GuALiBh@o@p@rM[|BMu@!RU qzNkeJGmBFe@LjAB|@InAGeA!RU ozNqzIBgEWcGSjF@lAVs@BJOdDHv@?c@N?!RU g{NulJDkBGcAMhAHlBDG
!RU _}N{aK@o@DK@XAn@Gb@?q@!RU srKy{F@r@OZEl@G_@@i@Xs@!RU wsKoyFJa@JO?OSBEJAj@BN?I!RU {pLccLCQNb@EXIJCEBGBi@!RU yqLycLH
ANNAf@EFQa@?[!RU {wL__LFCGRQNO@QGFINDNSJA!RU }zMoz\D?FTKj@EMEi@@IF?!RU orNqnJBKBTIl@?v@IgAHU@Q!RU wtNasI@CJHBf@AFGEELG
QDk@!RU _uN{yI@CDBHt@@\G\Ck@ANGm@@g@!RU uuNwuIFL?jAQo@Hi@!RU cvNmtIHeAEQIb@Dr@!RU mzNktJBCExCAUB_C!RU }zNoyJDXItBCe@Fi
B!RU {|NkkJ?e@Ei@CH?n@FX@C!RU irLyr^NABD?VMNC?Ak@!RU qyLugOL_@HDHZPFTILn@KKk@CGKUIAI!RU caNqkP@QP`@DIBD@LARQ^GYCs@
!RU,UA sdIoeE?SLIAe@GYCIWIEGGDEAAG@[Lg@AUBMYu@Do@CKLEMc@@Ud@u@T@JGF??ILO@KPWF?DDFx@D@BKTOP?DDDKAIFANVBQEQDo@JK?]GY?Y\K
Dk@FNH?BKVGFKLABCBND@VIHULEDG?QM[?u@Z_@C[DYH@BKWs@GeAKQAYPKHWP?VYNe@ROGa@W??YNKD[C_@JEF_@LQAUKUXS@MCUDWTKLc@AQKUDYPRJE
RSNBXd@LDDn@H@LQB]DGGKBGF@FJCf@JN^LBi@JEDDROLRDKAOBED@VZN?DNHGXFBJA|@ELBh@EL@h@LJRF?LHRBh@HJLDR?LLDA@SFBHNPC!RU,UA y|G
wyE@HKZCBS@MPA^DDAFUXEP?XS|@?NCHL@DD!RW,TZ ~M}}D?QIEDQEMu@KKF?DQA?DQGq@@?FSHO?Qb@]HAFKBEC!RW,UG tEm}D?XLBVTBFLBVh@CJOB
IDHJCFFP?J!SA svCiaIK^@X[KY_@IRTRQACP!SA uyCq|HyFbD_Am@oAl@Ja@aB|CoAXKpAyDnA!SA ieBmjGwE`ByC`DwHtCqBbEwCtBsDn@mAi@sGhC
uBjE_Bv@aAQ}PrKG`C{FkA!SA igBufGWXHFDG@DEVUNGLPCZc@CYDEBHJUUA!SA,YE wuB{cIlAxPDPtAnDhCpBhA^Zt@Ad@y@j@EFJlAQpDWr@?fBDPC
^Dd@AJJJEPLNID?^Y\G`@JTXXJOJPVFNCRDNGDKJFNAARXFJXJ@HT!SB jhAcj^HOHR]d@KBBRKP@JSHGEDQp@qA!SB rbAyu^?r@Q~@a@t@g@@Gl@UCn@
kB@u@l@c@VB@S!SB xy@uo^r@AJIGGRMe@@i@XILLG!SB t|@cl^[D_ArABtAa@f@FVj@Bt@o@\_DMc@!SB rw@qg^DEAMFECADEMGIF@FELD@BJBA
!SB ht@{z]BMD?DL@KDDFCLL?NONWCBKI?EIH?CI!SB rt@mv]OKK@EH^\HONEDSONMC!SB zz@eo^DO_A\SGo@X[f@i@Iw@n@@^bDu@tAwA!SB nt@gy]
JCc@n@WBLMYNJ~@S@ESi@WDa@l@EAUTQ\MPBCP!SB xq@qt]BSSI[DKNDPRH\S!SB fo@as]`@TFC@JK?AHK?QPQBKUXUBQ!SB zj@{l]DIHBBVEJWKHQ
!SB vgAgr_@D??KF??ZQLEG?KBMDB!SB |aAkm_@G?CT@\RJIBFHJADGEGJCQMAWKQ!SB dt@cf^HEg@r@}@fC{@hAk@XJ{@|@cAN}@dAwAJNVS!SB ~l@
qw]c@bAw@\y@`BBRRAlBmB\wAMO!SC b\eyIHQDABDFOIBMAILIACB?BH@DHBC!SD ufCwpEG}@!SD ohCoeFdAAtBsA]h@tMaAjDiF!SD,SS az@}sEA`
@GBi@C[Mg@?WHiAxAUPQn@SGwCRQIo@Aw@MA~Aj@C?dCz@u@lA?l@OrA`Bv@ZtBpBDL@~@DLq@x@{@|Ah@lA\@\XPdAZj@RNTAA|CIHk@RAbDXlA?JGLwA
jAENYPKRa@BMJXtCVJNAVHNLLTz@@\Td@Bb@RT?Hb@NZLL!SD,TD {xB{tCrV?D@?BGVCn@Lt@E\@N^b@J?TM`@BPHBJTTNBFJ`@CJh@HPFBLKVEFDHAFS
NCb@bAb@ZHGPCJMVCNKH@ZXPb@|@\TMFKAa@QQXq@\Nz@UXBG]vALPIL]LE?[\G`AP!SE uoJofAC~@bCSBcC|B`@?i@|@BfDmEX|@b@e@KfAxBwB|@j@A
mG_@e@}@Z}@aBNaFiC{BcB?e@k@sAt@Vk@BM]p@@}@}@\Wc@_@lAAiB[vCWkFsA{@|@m@w@iBc@XAgAS`@Tr@Qh@gAwE?fA_@_@P[KGiCzESzCO]mBn@@c
@u@j@KwA{@^y@}@s@~@UqCmAhAh@eBc@kAGbAc@aDm@}A]LXo@gAcEcC{DkApBo@mBw@|@TcAW`@e@uCUdAMPd@aCk@f@]wAh@yAWsE!SE geJ{iBGHJNn
An@DTv@f@hAAY[aEiB!SE uhJ_vBn@v@^AN_@|A|Ca@]BPe@RWOa@HgAmBNWQIHe@!SE kiJmwBBMDb@BBDCDDAHIFMKAWBAAG!SE wiJkhACB@J?ZBBDM
?HHA@KCKKIBEGA!SE }jJyhAR@DPCVDLCJF?KHOWEYIEJW!SG uGwhSBGFDJXIf@UMCWJY!SH lbBvb@AIHCD@DFCBBD?DA@ICGI!SI }{GutAFG@b@BA?
CD@!SJ ypMwvBH[FBLNBXYv@GOAy@!SJ m~Mg~C@Sf@hBJDANQ]Ss@MY!SJ geNcwCe@rF_@eAObAB|GTbDb@{CjAdDAeKt@jABeDkB}E!SJ }gN_aCDs@
MqFk@DUb@CnDZlEPeBLd@PaA!SJ yjNqgDAIEp@O\?b@DFLMFk@FIEi@EC!SJ _hN{jA@p@OF[dB@j@q@|@Or@WLJgBRc@FVNi@N@NyBh@u@!SJ clN_wD
?u@HhAK|APxCCr@OgBIKLkE!SJ omNs|BAiALgAL|AI~@CSEDEE?F!SJ coNk|BDW@FCTB`AAFECAHCa@Ds@!SJ aqN{cACAC^@^D[?TFOCq@CJ?A!SJ m
jNc}Bg@qGaAfOSfAc@y@e@hBr@jCWYKd@c@eBcAhJz@`CjD_DsDxJt@dCt@_@g@zCWe@BfEi@oHS`@LfI\[YtE^m@PzCvAmBg@qDl@vA^eDKjFXqBPr@Ts
@RcGHfDx@aCe@wIUdAKi@WZNiBq@oAf@QJv@Xq@s@}ELw@f@bBBaEbAdRXSSrCbAiAk@aRJj@RaAVzMN}ET{ADPQlMdAkBb@_LVlE|@gDYiDQt@cCkCMgC
cBUOiCeAZc@sF!SJ mtN{mE@kBP`DJrFEXYcI!SJ wtNopBFaAKu@KvALf@@G!SJ msNwhD}@bQJ[f@~Fk@m@Il@Go@QrBd@DIpANo@~@z@]fC[q@JfE{@
lFRd@BwA`@J[bDh@mB@fJNeF\bDd@eCQ}TVhJVeCGnHrAsZq@cJe@?o@sGg@H!SK,UA omHiiCa@AUa@UKM?EGOGCMOC!SL gj@vfA}AlEi@aAy@vCi@KM
v@aAXVs@}@]`@v@}@NEq@c@|@!SL gn@bmAOVBr@FLRcAPKAE_@C!SN alApgB_@L[k@JIDqDSY[BCWGCH^l@Pa@jA`@dAUr@QGG@l@\cB?!SN }sAnfBq
AMl@h@c@HGa@c@k@ThAj@HmBb@iArBa@oAoDwB!SO rIsbGaDqAqIuIkI}MoK{J_^_QuDSWaBBpAwGw@_@`B~ApC`ArO`B~De@fCbBjFcAdCyCfC!SR m`
@pqI_B]_@tCBhAJEDk@BEFt@]rCx@DWFi@jEhBx@!SS,UG kYksE|A`BA`AY^Vn@FlATb@RB@@CNKHARSDWVTPBXDFUj@CXTl@d@R!ST qAwh@LMPAZRPX
q@JOKK]!SV ytAbrPf@y@JoBj@{ANaASr@T}Cq@U!SX uoBzhK@@CL?@A@AA!SY qwEy_Fu@Re@CQMk@F_@f@a@WSF?MMG!SY,TR o_Fm_FAMJCH_@YGAM
GE@Ko@ADOEE?c@O@CLGAGFMBIGQ?i@MN_AFKL@BGEIA[Di@Sg@Ea@]oAHs@`@q@A{@Fi@OiB[sAWk@S{@Ce@J{@Cw@SiB[g@DA?MHKL@JC!SZ,ZA faDuf
EBVo@nABV\d@z@\d@`@LB~@CBCGKVOT@f@e@TmA@wAk@Dy@I?ODG!TC egC|_M?QDGAABGMDHIMH?XCFLC!TF dqHmoLU]?EJHAQNPDADBBPSD!TF jrH}
wLf@n@J_@GzCj@yASP@q@PZLOAjAc@V^NEd@[n@j@f@Gt@kA_@S^Ia@Kb@U]WTg@m@NS^h@Ww@~@d@SUXSEo@[[`@IAn@LVEe@DPL]BVBmAo@kBXi@
!TF z`H}bIDGFHATKHIO@GDA@G!TG ye@cIDd@Nn@!TH cf@}|RsBdBCnBcBnCcAZSYt@?bA{@cLnC@zBwENmJmD_FJi@_ABoChDZNoFjAo@Zw@a@EpB{@
!TH gg@ypRcKdH\jAcEGcFuA!TH kp@cfR@CDFF?AJJBADW?EFs@EBIJADSTFLC!TH }z@mpRDCRDDF@L]BAEBOEE!TH gjA__SLGEJD??PQ?QFDQNK
!TJ,UZ ozFozLFbACFWJC\GAKDCCEUIIUg@MGEXI@DMCAk@r@?PRBHJVt@Hh@LN?JY\EPBJHHX?DTl@UH?ARTO@PIb@LvAHUGo@JKD@ARDLGFB@LETQBFW
NREJHIHBJh@DLPBABb@QzBNl@H?@Jd@F@FJ?P_AR?FCB_@EUB[XMHD@LJAFF\CTGPOXc@PB`@PFX\Ll@j@TDVCTF!TJ,UZ k_G}wLDMHEAFMJ!TK ly@~l
`@@AC?ABBA!TL jx@yhWJl@BDFDFX!TL ~v@wkWmA{As@}HTcAfBfDlBxG!TM }cGwfIjCwA}BT{@e@[kD|Bq@xAkCf@XIlAj@]FfCs@RVbB_Af@xBb@tA
?v@u@q@RHcCf@d@VGV}@?dBYKr@d@j@M_@@AqAtAsAzHL!TM,UZ ohFw~KGBIIMJUE]?a@YGDQ|@MNWdAHZCZi@lA_@l@YdA[h@QNBd@o@vAi@l@aBpDWZ
UDMCo@PM^OJ_@P]JU?WRYl@Ij@TPDJANIR?NC@FDGHALFjAc@lAGDOAMQa@TIIDYAC[^Ib@CACOQDIACKE@CLOP@vAK`@UFML@ZEVo@z@ZJ?PGb@LZDEJ_
@l@c@@PSBGHGXBLIH?JLTNEPHDJFCFl@An@P`@VPHZDDVCR@PIPANIBQTXKpE!TN knE}fAE`AqAZZz@m@B@lA}A~@qEeFsAV}ApBsCcCm@NdAhCM`@kAO
DxAg@NpAbF!TN orEucAFMRREBPHQJ@P_@?Ce@JK!TO ~bCdea@DCHLJ?@DKJGVKDIIFDBCAOBCDB@C?OGEAG!TR o_Fm_FoAVcAuAu@f@lAdCu@bCvBpC
b@fFgBzCcAhGbCr@TvCu@pBw@?i@`C~@pAo@OZxACz@gA_ENtE}@gAQtA}@b@_Am@w@hE_@w@q@ThAu@[aBg@vAo@cAmAxAy@aARlD}AO{AuBNkEk@?b@}
Fe@n@e@eFMhCk@n@g@_@Z{K}BmE{@sEMsIhAw@BsCvAgAUgAxAyHe@{Ed@mCuBsG!TR ieGcnDxAi@v@oDl@VBdHzDjGw@Gu@yB[|C!TR }yFqaDC?@HKA
CFD`@NRDUIo@!TT {aAj|J[UXvCNc@dAEj@|AOyDoBB!TT }eAhyJN?Xt@CH[a@CWEE!TV jt@}~a@CAC?G?@AD?BABD!TW mzCmxVYc@w@tAl@fB`GnDn
CVzEaCqFiCwIuA!TZ f\}sFlGpA`EyC`Br@`Ba@hB^fCcAhDItAuC!TZ vn@kxFT@^L@LLJ?JGFOSIAEUAFGMSK!TZ nf@cvFREFJGLWBLBYRLBQN}@@MQ
WE`AWZ@@OO?f@G!TZ x`@wvFMA?IIFIW?FIPBSMJKGGHKGQFR[QGPCTHFAECZ?^JEBLHGP!TZ,UG fE{rE?dRAHNZ?`@!TZ,ZM xy@wlEM`@IFEd@WRAd@
MRAL@VGBQCG\BVSVU@MT?FGFDPGHFPCPIL_@Xg@N!UA keH{mFBdCvAzC[LX~CfBrCHb@s@gAa@\`AjAxAe@!UA g_HeqEF`Fi@lCSu@GhA_@b@XaDe@aA
B|BkAFCTKESLELGBxB_@]zA`@BN|BnDxD_@j@xBC!US eqHd~VpA}@\n@nAaBl@h@vAMt@lAGfAu@u@l@Gm@[ZKgAX[m@]JfBrBGu@L~@gBkBs@\DTLKDB
BDoArJbHmBEiAJ~@j@iAz@f@u@RjABGmAXeBIfDhB]lKf@nDbB`GcB~Fx@tAeBtDW|AwBdA{@[`@p@D`@cBaAY?oCTR@GKKCOLUFGAvDlBcAeAjAv@TpAc
@v@kBjBRfF{FrB?jBiLv@SnAsD`DkA!US kyGzbLh@[L^Nk@b@j@FtBt@t@_@rAp@JMv@SW]RxBlAU`@l@d@e@Ch@Jk@Ft@X{@B`A@O~@hCzBx@Xf@s@|@
xAvBmCScAo@p@?a@lA[\nCm@Hv@~AaAO\\a@XxATJxGdBbEeAA[RfAKtAfAH{@dCTs@GC@jCdAtAjBq@GuA`Ce@]Mu@]Wb@hAd@f@rFmBdGtDgD_A@n@yA
E`@f@o@v@[eAKhAi@m@Fr@sCkB~@|Cn@m@Ib@nCc@aAx@d@Ad@{@r@IwAlCPl@}@q@]@IHlBt@I{@bB}Cr@HCf@uAtAOX?LjBsBJu@l@CS^d@No@l@ALxA
iBu@tB?pAXwB`A]MgBbF_ByDtA~B_@o@pA^[InAT]Pt@ITm@AEHhA?EgC`AAaAe@\Y~AtAc@rDr@sBv@x@a@~@b@[HoA[Qd@S~@dEEJKMSTZ@NMvBnBc@C
OFx@JVrCvC|BhBxDEdATo@XVs@z@`Aa@fD`DTk@pAr@~Do@zGwCvBOqC\e@p@jKaDbIfALjCUNMCGEPi@qBtASjAoBv@m@m@b@r@}AK\`AcCrA@[sAa@Wt
@jADa@VsEi@mEpEe@hBtAbFyA`ATo@GG[~@Q_@GDLr@XYw@|CBoAURZbEO{@a@Zx@z@Ff@]c@INf@^DJDjAKu@{At@rATW|Cv@dCm@tB`@j@f@o@[cB\`@
Xc@g@a@DWrAT?v@zAuCn@nAm@Y}@jBUfAv@_@h@h@u@f@l@xA_@xABk@cAVL`Ay@x@z@zAa@nHy@B|@D|@nDQKMg@GAc@nBjAm@~@bAfA|CEm@l@bB]m@Q
bCz@q@IlA`APAx@J]r@^EbA`@s@fA\YfAd@ABaArAXlDsA!US irLhpZ}A|LZrIkBl[LpNUq@?rDCmBOtAg@c@NzJiAjDlApD_@h@m@{Bs@rDjBtGP|HUy
@r@`EPgDFjBz@KYfA_@i@@v@Wq@|@fEDfCJLHrAUsAKh@pB|EfATt@`Bl@fO~ARJdBpCwOdBuAKoGb@R?yDp@hAf@oAUuFn@GIvGcBhDR\bAsC`@LNK[mA
LiA\WQ`Bz@dASjJUdBScA{@NB{@ET?hBxDdWtAeLJxDtByCb@{QUYOdAKo@~@iA_BaEY}Cj@m@j@p@EhAZX\qBtAg@p@x@BxF`BzCLnC[u@OnDNb@Vy@`@
pBj@MYaAd@jAXw@QlBnArBr@WFdBXaARtALsAb@Rt@eB]BGOAOKJ]g@]iAh@vA\HJ\RuB`@nADaIJhARgB^v@e@t@l@zAo@]]dClA`B?wAR\VaBbBmBa@y
He@OOp@{AgBD{@nArBd@[YEA[j@JhBcBhAr@@oAPx@r@c@XbBN}AeBoGz@wA_@y@hBsCQa@y@f@oAiAZoAX[S`@Eh@HVb@Jf@gAmB{GrA^jAzBXOAYF_@D
IJ|AzAR^{@b@rDx@hAr@GGjAQYbBbGnAlAh@cAc@`FKi@X~BxCpH|@@Yy@O^WEb@{BcAPr@g@IyAgBkAEi@Tu@\jADo@cB}Gt@k@}@QMkDo@G@_@ZVFa@m
@}@EhBa@k@kBwJ}@i@Ef@mCoHSyC]YAn@e@q@kAiDy@fE_CaDXw@]a@In@i@cCm@bBL_BwCmEgBkL@c@bAbDh@sDR[g@nG|@hEdAQ~BnBJQNiAa@sAbBdE
NkEeA{@OaCa@BXw@y@Ej@OBUoAWp@We@e@RcCs@cAFbASIc@yA?tCa@aB_@bBaBaE`A~@Tc@Eu@y@Gt@g@WMUiE^|AVcCRxBJuEj@|@ReC_AeBG[pA~@t@
{D@p@LcOc@y@b@UNb@b@aFeA_Dn@{BCjAh@IFJqAb@x@@\jAfAyGJ^tDeKOy@[ZH_B{AnBBjBSm@Y^|@iDy@IZmAPz@h@q@j@PSuAn@mAeEzAZo@m@n@]g
@xEuBb@wB{@c@Ci@xAx@QkAf@b@`@a@[[FcADQKtAnAmBc@`CTcAp@TEkAd@dBPuCn@GDoAd@b@pAqEJ|ApBh@Pi@{@g@K\q@sDZd@^w@bBK@q@`@xAg@w
B~@lBp@_AgBkC}Ab@_@]!US eqHh`WB?AGAA!US suI`|XDED?AFMLCFGBEAAMBDAGDMBA?@D?@JBG!US ivIfsXBIHZM\CEESBCGM?CL?!US awId}XGE
AJI@GIJSNIHNGFD?ENAG!US {tIj|XBEA`@I?KVGI?PMFAJEG?PICSP?SIR?ICHCMIDAMRGPUEXDQBHBQLCXc@FGFFFK!US {vIxtXAYQAOBOb@JFPM?JT
FBGEIKBLK!US kxI``YCA@MHDBNCJBFIDC??ICDC?EUBEHD@E!US iyIzvXTc@FAGFLBCLJKHBKRa@H?CKABC!US iyI`aYF@@HBBAHDANFGHE??DCIECA
FKOBY!US s{Id`YE@BD?VEDALD?EFFD?FJKFOCIO?HMGU!US i|Ixk]CQT?FFAVIDGQEA!US mzInqXf@@f@j@IVOQQAXPA^_@e@g@Nf@CVXg@GDPf@B_@
x@[g@OLIa@Ad@Gm@Ih@?k@OTK{@t@}@TA!US o}I`bYAYGZCaA\BC^Vl@GPYUAM!US {~Il{XI]TAHPEWTu@BT^MGJH\IPIIGL?f@OJOAO]!US uuIzwXZ
BCv@}@RHh@OYA\UIQNTJYdBS?DgAYv@]k@?|Aq@o@u@VE|@a@FBuAt@Sl@qBfAiA_@jA`@^@oAFf@FaARI@ZJ?Mq@`@@Tj@Gs@f@B!US m_Jz{XIBCJ@j@
TZRo@Ga@MBGI!US c_J~wX\MLZ[t@]AOHDWTU@]!US u`Jdd]FC@HGCCD@HF@DGFVNXEHSQM_@AOBE!US m`J`b]E?BGIH@b@JLBEBUIW!US _bJ~}X^OF
LPE@]AIIDDMI]k@x@?Z!US a`JvcYHILPLMKVXOZJCPi@@XF@RPSPFs@XIS@XKAOSLC?WWAOv@Ok@Et@a@HJYUDHg@Q\Hq@XUVPa@YF[NJVGIb@HMND
!US wcJ|cY\aCOFDq@TUl@ADNm@bA|@u@PjBqAJFJ?BQX@]Yv@KU!US gdJtz\@EBHHv@LD@D?LMCAPCMAHS]FKFDIWBc@!US idJnnYDIXNBh@QCQU?RM
ABJSCFk@HMANLE!US saJjhYpBHiAjA]g@Pr@_@UNd@]M?p@[CMc@If@MS?ZQOUbA@e@GX_@m@FSLVFqAbCiA!US mhJf}\BUOHGLI\FJN[?MDA!US egJ
~u\f@f@QxB\iABpBPi@NrBXj@Jg@p@tAA^kAqA`@fA_@[Ev@Fp@?mAp@f@aBdBaAuBDg@TP@a@VIT[DWkAp@D{@e@bAOq@r@_@Se@WXZu@e@JLe@c@l@R}
AFNZ?c@oAN_@Xj@LmA!US giJlsYJ?HJG@AHGE@LMGCHICEKP[HH!US }iJz}\O[HO?OJMF_@BTIf@KJ?DFGC`@!US ueJ`pYk@j@AWi@|Aa@U\w@m@jAE
[UP?SZMBQ_@FJcCVz@PWe@u@T}Ab@?Qv@\e@i@nDt@iBEyAr@SDp@y@tCx@s@Nz@!US akJjhYDOBw@Yj@ANDVJK!US ycJtfYa@u@YRD_A]h@Hm@kAxAs
@BpAeARa@qBlAAdBm@t@f@IBc@VNzA_@J{@Hj@Rs@Ap@PSP`@h@COs@!US qkJxt\P?P\U^JPLSFv@WDj@j@c@tA?_ASf@@cASAIVMm@B]ZOSML[IQ`@BS
a@!US wlJ~x\EBAMM[?SN@NZIZ!US cnJ|l^Gc@GOp@h@Bd@OAKPHQKCGU!US gvJ`}[GMWILJC@?BJ\?SDT@UBVA[!US ywJlv[Ce@n@pARFDVFGFFLtA
MEG]CJIYEDo@cBWA@c@JR!US oxJtp[AS@A\fBGNMe@CTFJIJQY@o@JBCq@DL!US qxJtz[DLDIBJAUDBBXBGDF?WHHBGCKKEADYUATGYGB@HGDJ?BNKCP
LAI!US }yJ~m[H@Px@Dt@KG?a@AEADEa@CBGi@!US _{Jv|[@SGIBGCCOJCJ@NBGFJH@@C!US olKru^GPBn@FHDUAk@@EE@CE!US gcDn~Qb@EiAPq@RI
?KF{@@KCCAv@?`@G~A[!US ylDv}QEA?EbAj@r@P@HWEu@WG?DGUKMM!US mpDtyQ?EJBZv@VZKGK@CSYg@?MIA!US sqDfwNCIDCXH\@JC[JUDKAGI
!US gwD~|PAKGAGKOh@HVVg@!US }oEvcV@EJ?FE@_@SLEXGF?JFE@I!US wsEfmVF@BMFAHZELOLGi@!US ssEbjVACEFHLIXC^B@DIHABIEs@EC!US w
_Gp`MFlAZ^AZq@iAb@jADjDb@t@C\`@X?u@N`@s@aGDL{@kDAL!US uaGxtL?CTMD@?`@KZBg@IMDLKGC@!US }aGbxLBKHA@d@HNIL?MMKIUBACEBCBD
!US {jHv{VNDCHMFBJQLQ??JKLG@[QAKTOCLNXF[b@GOET]!US cnHz_WHK?LITSFCIP]DF!US aoHd~VKT?JNTDEGCHI?KAAKHGAPOGM!US wbIfva@BE
NFDTLC?DIFCXI[G?Wp@Gs@NUCk@Jb@!US qcI~qa@FMLPVBBVI^D^HJIFOqAGMUE?M!US ubIvma@FCDHEBJR?VL??RSBVP?JMAS]APEABg@GNEMILGCEi
@L?HP@c@JC!US _dI~ka@FWCCADCCAICC@FG@GJ?LJHHE!US udI~x`@B_@LhBIf@D\Oj@Ca@D@BQKk@Jo@Cm@!US mfIpt`@HUB@Lj@ARQMIW@E!US me
I`_a@KQM@Kb@Rp@Hi@NTCTFGA\DKHRA|@NTB~@EiDKDJUKGAJ?aASRCU!US ihIfi`@DELHANJRAFE@SUCM@M!US miIpc`@CPFVALFFDIESH[IGI@
!US ulIbx_@\tAb@b@\z@PbAYo@k@QS_@?s@KLOCWa@@uAXH!US ynIhn_@d@|@KJT?OXVG?r@d@bBIbAm@qDCb@MA@[OFLm@ODAWSvA[YGmA`@Cc@o@R]
f@fACy@!US iqIzj_@?OJTALHJGLDLONKGGY@MFACKFMBN?O!US qqIhi_@?CBN@ADDAFE@CCCDIK?TA?IIDGESJL?CB@D]BP!US swIjf^IG@ELHCLDDD
E?NBAb@d@CDG?W]ANAIILBWKFHQQHBWEDAIEBIKHEDJNC!US iyBbg]^Et@|Bl@`@Wh@kCb@q@k@u@Fz@mCjAu@!US oaChs]LIHDDXWDGLGMBSDG!US _
aC~m]NCLLJfAe@HE^UNUSXWIg@\w@!US icCtr]@GF@L\KtAUGHeB!US mdCtx]FKHH@TONDJQ@@JJGDTy@d@A_@W]b@YL?HKIITC!US ohCtg^AEDEFDD
AJRLFADK@KIIOGA!US miCrb^d@DPTC^Yd@[MM_@@g@LK!US i`Ig`b@FMBl@GAK`@QVGj@KRCGHo@Xg@@OHG?IB@AW!US wcIsbb@OZL\HAH[GUIE
!US wdIgua@DIVZBKB??f@BFNHKRO]C[UGCQ!US }fIy|`@EK?`@HP@RFF@o@BGB@AOQDCC!US eiIkz`@ESAb@IKCLDNKACHC|ANb@@a@H@Ca@PHHc@O[
FMIM@W!US gsIdw^BGD??T@I@BI\GJ?CGAJk@!US mvIxu^GUDEH?JH@JMPE?AK!US ytIdz^Mz@\p@AdBl@fBEf@a@TaA_B[oCBm@r@c@Pw@!US }wIbj
^?G?RBIFDGZG?PZi@DO]HGFF@CCMKIDCJHHG@DHO!US sdJ~f`@E[NLDPDDGA?TEBGQ?O!US uuJzi_@RdCLa@BRo@zDk@`A?}Bk@cCZ_Bl@HV]!US exJ
zs`@FQGb@Bh@a@zAMCGUNCHSPw@A]HO!US ojKr}_@VTCbBl@~@qAxCSrAZrBg@pAw@Wd@o@QkFNm@X?h@kG!US stGniLPKFJCLJABDENIBQIGKBO
!UY xiEvjJzA]n@~@|CBhBiBCmCzAgD]{Bh@qCqA}BTc@yDyC!VC aqAl}JWMS@EHPPL@DAJO!VE ot@bvJ^zF_@~@ImAiDeAwAzCLd@ZSP@_@Fs@rA\a@
K`@f@IND@F{@?l@ReBr@XFPb@Sj@EmAu@XVn@q@O?uBi@_BLbNb@yBvAzGm@fDiAfA^pJmCt@u@rFqCnAbAv@p@QOmAp@EYhAXW|BrHtEkBtADr@rB{C|A
qDkBeDlA{@_C!VE yt@j|JDEFFCBFA@l@KG?IFIE@GGAO!VE mw@v{J?GDG@DBCD@JLJ^KM]S!VE sdA`nK`@K?HPJB^UV?l@QGE]JGFYYMKSFE!VE ev@
|{JKk@RG\^@n@DN_@GMc@!VG }qB~rKEE?ECE?EAF?N@BFB@D@IAC!VI }mBtrKAEALDJINDLCFRBM}@!VN ieC}aT^pBlAj@OnBbAa@Zx@|@Iz@xBzDdA
pC_BZcApAMKX?NbHoHPmAj@?_@I?OjC{@h@_AtMgB`ABm@P\^t@[Kd@pB[s@TxC^bCjE~@pCy@hBj@^`@i@GhA^iATHi@xAtAeAqAfB`CsAsAnC~BiA~Ch
GiF?i@q@}AbC!VN y_AoiSVA\JPCCFg@HQRI@?OOMNO!VN k`A{zS?AGDCEGDIAKRLGDFTCHMCCGF@G!VN qcCk_TAEVZHNAB[IAEMAHKDAAI!VU xxB}a
`@FMXJO^QJ]CES\CDM!VU nuBia`@O@QXEOERQB@Zl@BVy@GI!VU pmBm|_@@GNFFL?PENEADLKKEJFJCFe@a@BYZS!VU `hBcz_@@IESJ[IAETQL@HUJA
HZBRK!VU deBaz_@AWEGOR]JRRH^RUB]!VU reByw_@FEPNKZN^kAPMHHPQNe@GB]b@Kp@iAXCIC!VU laB}s_@AGS?AZHBBCHS!VU ~_Bez_@lAOLB@Ha
ANg@EJG!VU h_Bsx_@YKFf@XXDK?UMS!VU r|Asy_@KAFEp@Id@@?Ho@?c@D!VU j`Bks_@O]}Ah@SGBVh@F?TcAJa@d@rCKn@YIeA!VU jwA}u_@HQTFB
DAXWAIS!VU zuAqu_@FA?CIAESEFEAQLDNFBFANI!WF pqA~ka@HEB@BA@BDA@BABIBACG?EC!WS |sAfs`@j@B?z@y@r@KwAX[!WS dvAfo`@BQNE?|@I
b@UXMQA[Lo@LE!YE _gByjIdAxCdCPv@lBhClMxBdCCfC|BfGPlErBxB^|EQ`BcMfBs@~@Ke@{EB!YE kmAmsIAMf@nAHpAo@rAa@i@TaASu@^eA!YT nn
AoyGFCJDDCPFDC@POFACDGCCKJACM@KHIIJI@K!ZA pqDafBvSeJnCCh@zAjE_C~@^d@]o@AC_Ax@CQ_A`A_@f@kCiAgBM}FmA}Cj@aMo@c@JiCs@AAaDo
CsG}IeLgKoG{CiEsIeB!ZA tcHkjF@_@HOHFDHCh@IBMO!ZA,ZW tiCmvDEU@MCCCU?S^kA?OHUE_@B[Ii@Jq@CKFK?IFE!ZM,ZW dnB{|CHOBc@I_@Ra@
H?FMGc@C?KUHU@QXy@Qe@CYWYMAqAsA_@Ko@c@Yy@Wa@[gAAQMOSIOBOCE@UCE@SMAUMIMSSk@ASGO?OIa@Fa@EWDOCGBOAM
";

#[cfg(test)]
mod tests {
    use super::*;

    fn at(latitude: f32, longitude: f32) -> Place {
        Place { latitude, longitude }
    }

    #[test]
    fn the_map_has_land_and_sea() {
        let is_land = |place| land().iter().any(|shape| shape.contains(place));
        for (place, expected) in [
            (at(40., -4.), true),
            (at(-25., 135.), true),
            (at(-80., 0.), true),
            (at(30., -40.), false),
            (at(0., 0.), false),
            // The Caspian Sea is a hole.
            (at(41., 51.), false),
        ] {
            assert_eq!(is_land(place), expected, "{place:?}");
        }
    }

    #[test]
    fn every_line_is_on_the_map() {
        let bands = (-12 * 60..=14 * 60).step_by(15).flat_map(|minutes| band(at(-90., 0.), minutes * 60));
        for shape in land().iter().chain(bands) {
            for ring in &shape.rings {
                assert!(ring.len() > 2);
                assert!(
                    ring.iter().all(|place| place.latitude.abs() <= 90. && place.longitude.abs() <= 180.),
                    "{ring:?}"
                );
            }
        }
        for entry in entries(BORDERS) {
            let (codes, line) = entry.split_once(' ').unwrap();
            assert!(codes.split(',').all(|code| code.len() == 2), "{codes}");
            assert!(points(line).all(|(x, y)| x.abs() <= 18_000 && y.abs() <= 9_000), "{codes}");
        }
        assert!(cities().iter().any(|(zone, _)| *zone == "America/Denver"));
    }

    #[test]
    fn a_band_has_the_city_also_when_the_map_is_older_than_the_zone() {
        let is_in = |place, band: &[&Shape]| band.iter().any(|shape| shape.contains(place));
        let (madrid, paris) = (at(40.4, -3.68), at(48.87, 2.33));
        let band_of_madrid = band(madrid, 3600);
        assert!(is_in(madrid, &band_of_madrid) && is_in(paris, &band_of_madrid));
        assert!(!is_in(at(51.5, -0.12), &band_of_madrid));
        // Kazakhstan went from UTC+6 to UTC+5 in 2024.
        let almaty = at(43.25, 76.95);
        assert!(is_in(almaty, &band(almaty, 5 * 3600)));
    }

    #[test]
    fn a_point_is_in_a_country_or_at_sea() {
        assert_eq!(countries_at(at(42.24, -8.72)), ["ES"]);
        assert_eq!(countries_at(at(41.99, -8.64)), ["PT"]);
        // Just off the coast of Las Palmas, and once more around the globe.
        assert_eq!(countries_at(at(28.15, -15.38)), ["ES"]);
        assert_eq!(countries_at(at(28.15, 344.62)), ["ES"]);
        assert_eq!(countries_at(at(30., -40.)), [""; 0]);
    }
}
