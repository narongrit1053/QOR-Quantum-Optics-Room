//! Per-user lab stock and unit prices (`%APPDATA%\LabSetup\stock.json`), keyed by `vendor:part`.
//! Never stored in `.labsetup` project files. Pure cost, to-order math and vendor-grouped CSV.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bom_rows::BomRow;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StockEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_price: Option<f64>,
    #[serde(default)]
    pub on_hand: u32,
}

pub type StockBook = BTreeMap<String, StockEntry>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CostSummary {
    pub total_cost: f64,
    pub to_order_cost: f64,
    pub to_order_units: u32,
    pub unpriced_rows: usize,
}

/// `$LABSETUP_STOCK`, else `%APPDATA%\LabSetup\stock.json`, else the temp dir.
pub fn stock_path() -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(path) = var("LABSETUP_STOCK") {
        return path;
    }
    match var("APPDATA") {
        Some(dir) => dir.join("LabSetup").join("stock.json"),
        None => std::env::temp_dir().join("LabSetup").join("stock.json"),
    }
}

pub fn load() -> StockBook {
    load_at(&stock_path())
}

/// Loads `stock.json` defensively: missing, corrupt, non-object or out-of-range fields are
/// ignored without panicking.
pub fn load_at(path: &Path) -> StockBook {
    let Ok(bytes) = fs::read(path) else { return StockBook::new() };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
        return StockBook::new();
    };
    let mut book = StockBook::new();
    for (key, val) in map {
        let Some(obj) = val.as_object() else { continue };
        let unit_price = obj
            .get("unit_price")
            .and_then(Value::as_f64)
            .filter(|p| p.is_finite() && *p >= 0.0);
        let on_hand = obj
            .get("on_hand")
            .and_then(Value::as_u64)
            .map_or(0, |n| n.min(u64::from(u32::MAX)) as u32);
        if unit_price.is_some() || on_hand > 0 {
            book.insert(key, StockEntry { unit_price, on_hand });
        }
    }
    book
}

pub fn save(book: &StockBook) -> Result<(), String> {
    save_at(&stock_path(), book)
}

pub fn save_at(path: &Path, book: &StockBook) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let clean: StockBook = book
        .iter()
        .filter(|(_, e)| e.unit_price.is_some_and(|p| p.is_finite() && p >= 0.0) || e.on_hand > 0)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let json = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
    lab_file::atomic_write(path, &json).map_err(|e| e.to_string())
}

pub fn to_order(needed: u32, on_hand: u32) -> u32 {
    needed.saturating_sub(on_hand)
}

pub fn summarize(rows: &[BomRow], book: &StockBook) -> CostSummary {
    let mut out = CostSummary::default();
    for r in rows {
        let entry = book.get(&r.stock_key);
        let on_hand = entry.map_or(0, |e| e.on_hand);
        let order = to_order(r.quantity, on_hand);
        out.to_order_units = out.to_order_units.saturating_add(order);
        match entry.and_then(|e| e.unit_price).filter(|p| p.is_finite() && *p >= 0.0) {
            Some(price) => {
                out.total_cost += price * f64::from(r.quantity);
                out.to_order_cost += price * f64::from(order);
            }
            None => out.unpriced_rows += 1,
        }
    }
    out
}

/// RFC 4180 CSV of items with `to_order > 0`, grouped/sorted by vendor, part number and spec.
pub fn to_order_csv(rows: &[BomRow], book: &StockBook) -> String {
    let mut order_rows: Vec<&BomRow> = rows
        .iter()
        .filter(|r| to_order(r.quantity, book.get(&r.stock_key).map_or(0, |e| e.on_hand)) > 0)
        .collect();
    order_rows.sort_by(|a, b| (&a.vendor, &a.part_number, &a.name, &a.spec).cmp(&(&b.vendor, &b.part_number, &b.name, &b.spec)));
    let mut out = String::from("\u{feff}Vendor,Part number,Name,Spec,Needed,On hand,To order,Unit price,Order cost,URL\r\n");
    for r in order_rows {
        let entry = book.get(&r.stock_key);
        let on_hand = entry.map_or(0, |e| e.on_hand);
        let order = to_order(r.quantity, on_hand);
        let (unit_s, cost_s) = match entry.and_then(|e| e.unit_price).filter(|p| p.is_finite() && *p >= 0.0) {
            Some(p) => (format!("{p:.2}"), format!("{:.2}", p * f64::from(order))),
            None => (String::new(), String::new()),
        };
        let line = [
            r.vendor.as_str(),
            r.part_number.as_str(),
            r.name.as_str(),
            r.spec.as_str(),
            &r.quantity.to_string(),
            &on_hand.to_string(),
            &order.to_string(),
            &unit_s,
            &cost_s,
            r.url.as_str(),
        ]
        .map(crate::bom_rows::field)
        .join(",");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(vendor: &str, part: &str, name: &str, qty: u32) -> BomRow {
        BomRow {
            vendor: vendor.into(),
            part_number: part.into(),
            name: name.into(),
            labels: String::new(),
            spec: String::new(),
            quantity: qty,
            nodes: Vec::new(),
            platforms: Vec::new(),
            url: if vendor == "Thorlabs" { format!("https://www.thorlabs.com/item/{part}") } else { String::new() },
            stock_key: format!("{vendor}:{part}"),
        }
    }

    #[test]
    fn to_order_csv_guards_formula_cells() {
        let mut book = StockBook::new();
        book.insert("Evil:=1+1".into(), StockEntry { unit_price: Some(1.0), on_hand: 0 });
        let csv = to_order_csv(&[row("Evil", "=1+1", "@SUM(A1)", 2)], &book);
        assert!(csv.contains("'=1+1") && csv.contains("'@SUM(A1)"), "{csv}");
        assert!(!csv.contains(",=1+1") && !csv.contains(",@SUM"), "{csv}");
    }

    #[test]
    fn corrupt_and_weird_stock_files_never_panic() {
        let dir = std::env::temp_dir().join(format!("labsetup-stock-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let missing = dir.join("missing.json");
        assert!(load_at(&missing).is_empty());

        for bad in [
            b"{not json".as_slice(),
            b"[1, 2, 3]".as_slice(),
            br#"{"a": "not_obj", "b": {"unit_price": -5, "on_hand": "oops"}, "c": {"unit_price": 12.5, "on_hand": 3}}"#.as_slice(),
            "\u{feff}{\"k\":{\"unit_price\":4.5,\"on_hand\":2}}".as_bytes(),
        ] {
            let p = dir.join("stock.json");
            fs::write(&p, bad).unwrap();
            let loaded = load_at(&p);
            if bad.starts_with(b"\xEF") {
                assert_eq!(loaded["k"], StockEntry { unit_price: Some(4.5), on_hand: 2 });
            } else if bad.contains(&b'{') && bad.len() > 20 {
                assert!(!loaded.contains_key("a"));
                assert_eq!(loaded.get("b"), None);
                assert_eq!(loaded["c"], StockEntry { unit_price: Some(12.5), on_hand: 3 });
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_prunes_zero_entries_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("labsetup-stock-rt-{}", std::process::id()));
        let path = dir.join("stock.json");
        let mut book = StockBook::new();
        book.insert("Thorlabs:KM100".into(), StockEntry { unit_price: Some(42.5), on_hand: 1 });
        book.insert("Empty:Zero".into(), StockEntry { unit_price: None, on_hand: 0 });
        save_at(&path, &book).unwrap();
        let back = load_at(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back["Thorlabs:KM100"], StockEntry { unit_price: Some(42.5), on_hand: 1 });
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn summary_and_to_order_csv_group_by_vendor_and_saturate() {
        let rows = vec![
            row("Thorlabs", "PH40/M", "Post Holder", 4),
            row("Generic", "mirror", "Mirror, 1\"", 2),
            row("Thorlabs", "KM100", "Kinematic Mount", 2),
        ];
        let mut book = StockBook::new();
        book.insert("Thorlabs:KM100".into(), StockEntry { unit_price: Some(50.0), on_hand: 5 }); // surplus -> 0 to order
        book.insert("Thorlabs:PH40/M".into(), StockEntry { unit_price: Some(30.0), on_hand: 1 }); // 3 to order

        let s = summarize(&rows, &book);
        assert!((s.total_cost - (4.0 * 30.0 + 2.0 * 50.0)).abs() < 1e-9);
        assert!((s.to_order_cost - 3.0 * 30.0).abs() < 1e-9);
        assert_eq!(s.to_order_units, 5);
        assert_eq!(s.unpriced_rows, 1);

        let csv = to_order_csv(&rows, &book);
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 3, "{csv}");
        assert!(lines[0].starts_with("Vendor,Part number,"));
        assert!(lines[1].starts_with("Generic,mirror,\"Mirror, 1\"\"\",,2,0,2,,,"));
        assert!(lines[2].starts_with("Thorlabs,PH40/M,Post Holder,,4,1,3,30.00,90.00,https://www.thorlabs.com/item/PH40/M"));
    }
}
