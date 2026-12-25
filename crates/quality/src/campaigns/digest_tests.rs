use super::*;
use crate::campaigns::{OwnerScope, RuleScope, Schedule};

fn campaign(goal: Goal) -> Campaign {
    Campaign {
        name_en: None,
        name: "Cierre de año".into(),
        datasets: vec!["clients".into()],
        rules: RuleScope::Marked { dimensions: vec![] },
        owners: OwnerScope::All,
        starts_on: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        ends_on: NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        goal,
        schedule: Schedule::default(),
    }
}

fn numbers() -> Numbers {
    Numbers {
        clients: 40,
        score: Some(91.25),
        open_at_start: 20,
        closed: 12,
        open: 9,
        overdue: 2,
    }
}

/// An entity's words: Confiar's advisors and clients (decision 0112).
fn words() -> crate::mapping::Words {
    let mut w = crate::mapping::OwnerLabels::default().filled().es;
    w.owner = Some("asesor".into());
    w.records = Some("clientes".into());
    w
}

#[test]
fn the_progress_digest_carries_the_goal_dates_and_the_owners_numbers() {
    let c = campaign(Goal::ClosePercent { target: 50.0 });
    let link = Link::Dashboard("https://qd.example.com/d".into());
    let d = digest(
        &c,
        Occasion::Scheduled,
        "a@example.com",
        Some(numbers()),
        link,
        &words(),
    );
    assert_eq!(d.subject, "Avance en la campaña «Cierre de año»");
    assert!(d.paragraphs[0].contains("del 01/12/2026 al 31/12/2026"));
    assert!(d.paragraphs[0].contains("cerrar el 50,0 % de los hallazgos abiertos al inicio"));
    let facts: Vec<&str> = d.facts.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(facts[0], "91,2 (ámbar)");
    assert_eq!(&facts[1..4], ["9", "12", "2"]);
    assert_eq!(
        facts[4],
        "60,0 % cerrado de una meta de 50,0 % · meta cumplida"
    );
    assert_eq!(d.button.0, "Ver el tablero");
    let all = format!("{d:?}");
    assert!(!all.contains("{{"), "every value filled: {all}");
}

#[test]
fn a_pending_account_gets_its_activation_and_no_numbers_says_so() {
    let c = campaign(Goal::ScoreAtLeast { target: 95.0 });
    let link = Link::Activation("https://qd.example.com/activate#t".into());
    let d = digest(&c, Occasion::Start, "a@example.com", None, link, &words());
    assert_eq!(d.subject, "Comienza la campaña «Cierre de año»");
    assert!(d.facts.is_empty());
    assert!(d.paragraphs[1].contains("Aún no hay un corte evaluado"));
    assert!(d.paragraphs[2].contains("vence en 72 horas"));
    assert_eq!(d.button.0, "Activar la cuenta y ver el tablero");
    let met = Numbers {
        score: Some(96.0),
        ..numbers()
    };
    assert!(met.meets(c.goal));
    assert!(!numbers().meets(c.goal));
    let none = Numbers {
        open_at_start: 0,
        ..Numbers::default()
    };
    assert_eq!(none.closed_share(), 100.0, "nothing to close");
}

#[test]
fn the_dashboard_link_filters_the_campaign_by_its_name() {
    let path = dashboard_path("Año 'uno'!");
    assert!(path.starts_with("/bi/superset/dashboard/qd-owners-es/?native_filters="));
    let query = path.split_once('=').unwrap().1;
    assert!(query
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"%-._~".contains(&b)));
    let decoded: String = {
        let bytes = query.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    };
    assert!(decoded.starts_with("(NATIVE_FILTER-campaign:(extraFormData:"));
    assert!(decoded.contains("col:campaign_name,op:IN,val:!('Año !'uno!'!!')"));
}

#[test]
fn a_delegates_copy_says_whose_numbers_until_when_and_opens_the_dashboard() {
    let c = campaign(Goal::ClosePercent { target: 50.0 });
    let d = digest(
        &c,
        Occasion::Start,
        "a@example.com",
        Some(numbers()),
        Link::Activation("https://qd.example.com/activate?x".into()),
        &words(),
    );
    let until = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
    let copy = delegate_copy(
        &d,
        "b@example.com",
        "5001",
        until,
        "https://qd.example.com/d".into(),
        &words(),
    );
    assert_eq!(copy.to, "b@example.com");
    assert_eq!(copy.subject, d.subject);
    assert_eq!(copy.facts, d.facts, "the owner's numbers");
    assert_eq!(copy.paragraphs[0], d.paragraphs[0]);
    assert!(copy.paragraphs[1].contains("el asesor 5001 delegó a esta cuenta"));
    assert!(copy.paragraphs[1].contains("hasta el 20/12/2026"));
    let activation = tr("quality.campaign.activation", &[]);
    assert!(
        !copy.paragraphs.contains(&activation),
        "not the owner's activation"
    );
    assert_eq!(
        copy.button,
        (
            "Ver el tablero".to_string(),
            "https://qd.example.com/d".to_string()
        )
    );
}
