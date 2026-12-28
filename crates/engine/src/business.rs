//! Sponsors, deals, payments, income and expenses.
use crate::{engine::Engine, error::{Error, Result}, settings, util::*};
use serde_json::{json, Value};

const STAGES: &[(&str, &str)] = &[("lead", "Lead"), ("contacted", "Contacted"), ("negotiating", "Negotiating"), ("agreed", "Agreed"), ("delivered", "Delivered"), ("closed", "Closed"), ("lost", "Lost")];

fn date(p: &Value, k: &str, label: &str) -> Result<Option<String>> {
    match p.os(k) { None => Ok(None), Some(d) => chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").map(|_| Some(d)).map_err(|_| Error::invalid(format!("{label} isn't a valid date."))) }
}
fn currency(eng: &Engine, p: &Value) -> Result<String> {
    let c = p.os("currency").unwrap_or_else(|| settings::text(&eng.db, "currency"));
    if c.len() == 3 && c.chars().all(|c| c.is_ascii_uppercase()) { Ok(c) } else { Err(Error::invalid("Use a three-letter currency code such as USD or INR.")) }
}

pub fn sponsors(eng: &Engine) -> Result<Value> {
    let mut deals = eng.db.all("SELECT d.*,s.company,b.name brand_name,b.color brand_color,p.title project_title FROM deals d JOIN sponsors s ON s.id=d.sponsor_id LEFT JOIN brands b ON b.id=d.brand_id LEFT JOIN projects p ON p.id=d.project_id ORDER BY d.updated_at DESC", &[])?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    for d in deals.iter_mut() {
        let owed = d.f("amount") - d.f("paid");
        d["payment"] = json!(if d.f("amount") <= 0.0 { "none" } else if owed < 0.005 { "paid" } else if d.os("due_on").map(|x| x < today).unwrap_or(false) && !["lead", "contacted", "negotiating", "lost"].contains(&d.s("stage").as_str()) { "overdue" } else if d.f("paid") > 0.0 { "partial" } else { "unpaid" });
    }
    Ok(json!({"sponsors": eng.db.all("SELECT s.*,(SELECT count(*) FROM deals d WHERE d.sponsor_id=s.id) deals FROM sponsors s ORDER BY s.company COLLATE NOCASE", &[])?, "deals": deals, "stages": STAGES.iter().map(|(k, n)| json!({"id": k, "name": n})).collect::<Vec<_>>()}))
}
pub fn save_sponsor(eng: &Engine, p: &Value) -> Result<String> {
    let c = p.need("company", "A company name")?;
    if let Some(e) = p.os("email") { if !regex::Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").unwrap().is_match(e.trim()) { return Err(Error::invalid("That email address doesn't look right.")); } }
    let id = p.os("id").unwrap_or_else(id);
    eng.db.run("INSERT INTO sponsors(id,company,contact,email,phone,website,status,notes,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)
        ON CONFLICT(id) DO UPDATE SET company=excluded.company,contact=excluded.contact,email=excluded.email,phone=excluded.phone,website=excluded.website,status=excluded.status,notes=excluded.notes,updated_at=excluded.updated_at",
        &[&id, &c, &p.s("contact").trim(), &p.s("email").trim(), &p.s("phone").trim(), &p.s("website").trim(), &p.os("status").unwrap_or("potential".into()), &p.s("notes"), &now()])?;
    eng.changed(&["business"]);
    Ok(id)
}
pub fn save_deal(eng: &Engine, p: &Value) -> Result<String> {
    let title = p.need("title", "A campaign name")?;
    let sponsor = p.need("sponsor_id", "A sponsor")?;
    let stage = p.os("stage").unwrap_or("lead".into());
    if !STAGES.iter().any(|s| s.0 == stage) { return Err(Error::invalid("Choose a stage.")); }
    let amount = p.of("amount");
    if amount.map(|a| a < 0.0).unwrap_or(false) { return Err(Error::invalid("The amount can't be negative.")); }
    let cur = currency(eng, p)?;
    let (a, b) = (date(p, "starts_on", "The start date")?, date(p, "due_on", "The payment date")?);
    let old = match p.os("id") { Some(i) => eng.db.one("SELECT * FROM deals WHERE id=?1", &[&i])?, None => None };
    if let Some(o) = &old { if o.f("paid") > amount.unwrap_or(0.0) + 0.005 { return Err(Error::invalid("The amount can't be lower than what was already paid.")); } if o.f("paid") > 0.0 && o.s("currency") != cur { return Err(Error::invalid("The currency can't change after a payment was recorded.")); } }
    let did = p.os("id").unwrap_or_else(id);
    eng.db.run("INSERT INTO deals(id,sponsor_id,brand_id,title,stage,details,amount,currency,starts_on,due_on,project_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)
        ON CONFLICT(id) DO UPDATE SET sponsor_id=excluded.sponsor_id,brand_id=excluded.brand_id,title=excluded.title,stage=excluded.stage,details=excluded.details,amount=excluded.amount,currency=excluded.currency,starts_on=excluded.starts_on,due_on=excluded.due_on,project_id=excluded.project_id,updated_at=excluded.updated_at",
        &[&did, &sponsor, &p.os("brand_id"), &title, &stage, &p.s("details"), &amount, &cur, &a, &b, &p.os("project_id"), &now()])?;
    let name = |s: &str| STAGES.iter().find(|x| x.0 == s).map(|x| x.1).unwrap_or("").to_string();
    match old {
        None => event(eng, &did, &format!("Added as {}", name(&stage)))?,
        Some(o) => {
            if o.s("stage") != stage { event(eng, &did, &format!("Moved from {} to {}", name(&o.s("stage")), name(&stage)))?; }
            if (o.f("amount") - amount.unwrap_or(0.0)).abs() > 0.004 { event(eng, &did, &format!("Amount changed to {:.2} {cur}", amount.unwrap_or(0.0)))?; }
        }
    }
    eng.changed(&["business"]);
    Ok(did)
}
pub fn event(eng: &Engine, deal: &str, m: &str) -> Result<()> { eng.db.run("INSERT INTO deal_events(deal_id,ts,message) VALUES(?1,?2,?3)", &[&deal, &now(), &m])?; Ok(()) }
pub fn deal(eng: &Engine, id: &str) -> Result<Value> {
    Ok(json!({"events": eng.db.all("SELECT * FROM deal_events WHERE deal_id=?1 ORDER BY id DESC", &[&id])?, "payments": eng.db.all("SELECT * FROM ledger WHERE deal_id=?1 ORDER BY date DESC", &[&id])?}))
}
/// Records money received for a deal, in the deal and in the books, together.
pub fn pay(eng: &Engine, p: &Value) -> Result<()> {
    let id_ = p.need("id", "A campaign")?;
    let d = eng.db.one("SELECT d.*,s.company FROM deals d JOIN sponsors s ON s.id=d.sponsor_id WHERE d.id=?1", &[&id_])?.ok_or_else(|| Error::not_found("campaign"))?;
    let amt = p.f("amount");
    if !amt.is_finite() || amt <= 0.0 { return Err(Error::invalid("Enter the amount you received.")); }
    if amt > d.f("amount") - d.f("paid") + 0.005 { return Err(Error::invalid("That is more than what is still owed. Raise the campaign amount first.")); }
    let day = date(p, "date", "The date")?.unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    eng.db.tx(|c| {
        c.execute("UPDATE deals SET paid=paid+?2,updated_at=?3 WHERE id=?1", rusqlite::params![id_, amt, now()])?;
        c.execute("INSERT INTO ledger(id,brand_id,deal_id,type,category,description,amount,currency,date,created_at) VALUES(?1,?2,?3,'income','Sponsorship',?4,?5,?6,?7,?8)",
            rusqlite::params![id(), d.os("brand_id"), id_, format!("{}: {}", d.s("company"), d.s("title")), amt, d.s("currency"), day, now()])?;
        c.execute("INSERT INTO deal_events(deal_id,ts,message) VALUES(?1,?2,?3)", rusqlite::params![id_, now(), format!("Received {amt:.2} {}", d.s("currency"))])?;
        Ok(())
    })?;
    eng.changed(&["business"]);
    Ok(())
}
pub fn save_entry(eng: &Engine, p: &Value) -> Result<()> {
    let t = p.s("type");
    if !["income", "expense"].contains(&t.as_str()) { return Err(Error::invalid("Choose income or expense.")); }
    let amt = p.f("amount");
    if !amt.is_finite() || amt <= 0.0 { return Err(Error::invalid("Enter an amount above zero.")); }
    let cat = p.need("category", "A category")?;
    let d = date(p, "date", "The date")?.ok_or_else(|| Error::invalid("Choose a date."))?;
    let eid = p.os("id").unwrap_or_else(id);
    if eng.db.int("SELECT count(*) FROM ledger WHERE id=?1 AND deal_id IS NOT NULL", &[&eid])? > 0 { return Err(Error::invalid("This payment belongs to a campaign. Delete it here and record it again on the campaign.")); }
    eng.db.run("INSERT INTO ledger(id,brand_id,type,category,description,amount,currency,date,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
        ON CONFLICT(id) DO UPDATE SET brand_id=excluded.brand_id,type=excluded.type,category=excluded.category,description=excluded.description,amount=excluded.amount,currency=excluded.currency,date=excluded.date",
        &[&eid, &p.os("brand_id"), &t, &cat, &p.s("description"), &amt, &currency(eng, p)?, &d, &now()])?;
    eng.changed(&["business"]);
    Ok(())
}
pub fn remove(eng: &Engine, what: &str, id: &str) -> Result<()> {
    match what {
        "sponsor" | "deal" => {
            let q = if what == "sponsor" { "SELECT count(*) FROM deals WHERE sponsor_id=?1 AND paid>0" } else { "SELECT count(*) FROM deals WHERE id=?1 AND paid>0" };
            if eng.db.int(q, &[&id])? > 0 { return Err(Error::invalid("Payments were recorded here. Mark it as closed instead, so your books stay complete.")); }
            eng.db.run(if what == "sponsor" { "DELETE FROM sponsors WHERE id=?1" } else { "DELETE FROM deals WHERE id=?1" }, &[&id])?;
        }
        "entry" => {
            eng.db.tx(|c| {
                c.execute("INSERT INTO deal_events(deal_id,ts,message) SELECT deal_id,?2,'Payment removed: '||printf('%.2f',amount)||' '||currency FROM ledger WHERE id=?1 AND deal_id IS NOT NULL", rusqlite::params![id, now()])?;
                c.execute("UPDATE deals SET paid=max(0,paid-(SELECT amount FROM ledger WHERE id=?1)) WHERE id=(SELECT deal_id FROM ledger WHERE id=?1)", [id])?;
                c.execute("DELETE FROM ledger WHERE id=?1", [id])?;
                Ok(())
            })?;
        }
        _ => return Err(Error::invalid("Unknown record.")),
    }
    eng.changed(&["business"]);
    Ok(())
}
/// Currencies are never added together: Clipflow doesn't guess exchange rates.
pub fn ledger(eng: &Engine, brand: &str, from: &str, to: &str) -> Result<Value> {
    let w = "(?1='' OR l.brand_id=?1) AND (?2='' OR l.date>=?2) AND (?3='' OR l.date<=?3)";
    let a: [&dyn rusqlite::ToSql; 3] = [&brand, &from, &to];
    Ok(json!({
        "rows": eng.db.all(&format!("SELECT l.*,b.name brand_name,b.color brand_color FROM ledger l LEFT JOIN brands b ON b.id=l.brand_id WHERE {w} ORDER BY l.date DESC,l.created_at DESC LIMIT 1000"), &a)?,
        "totals": eng.db.all(&format!("SELECT currency,sum(CASE WHEN type='income' THEN amount ELSE 0 END) income,sum(CASE WHEN type='expense' THEN amount ELSE 0 END) expense FROM ledger l WHERE {w} GROUP BY currency ORDER BY income+expense DESC"), &a)?,
        "monthly": eng.db.all(&format!("SELECT substr(date,1,7) month,currency,sum(CASE WHEN type='income' THEN amount ELSE 0 END) income,sum(CASE WHEN type='expense' THEN amount ELSE 0 END) expense FROM ledger l WHERE {w} GROUP BY month,currency ORDER BY month"), &a)?,
        "owed": eng.db.all("SELECT currency,sum(amount-paid) owed FROM deals WHERE stage IN ('agreed','delivered','closed') AND amount>paid AND (?1='' OR brand_id=?1) GROUP BY currency", &[&brand])?,
    }))
}
