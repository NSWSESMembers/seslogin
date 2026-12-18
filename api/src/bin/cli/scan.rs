//! `cli scan`: walk a whole table, checking that every row reads.

use anyhow::Result;
use seslogin::db::{Handler, ScanCursor};

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
pub(super) enum ScanTableArg {
    Person,
    Period,
    Session,
    UserToken,
    NitcEvent,
}

/// Walk a table with repeated scan pages, reporting rows that fail to hydrate.
///
/// Every table is walked by the same loop; only the page-fetching closure differs, so
/// the pagination contract is exercised identically for each. Note the loop ends on
/// `next == None` and never on an empty page: DynamoDB's `Limit` counts items examined,
/// so a page can legitimately come back with no rows and more still to read.
pub(super) async fn run_scan(
    db: &impl Handler,
    table: ScanTableArg,
    limit: i32,
    max_pages: Option<usize>,
) -> Result<()> {
    let mut cursor: Option<ScanCursor> = None;
    let mut pages = 0usize;
    let mut ok = 0usize;
    let mut failed = 0usize;

    loop {
        // Each arm hydrates a different type, so collapse to the counts and errors
        // rather than trying to return one page type from all five.
        let (rows, next): (Vec<Result<(), String>>, _) = match table {
            ScanTableArg::Person => {
                let page = db.scan_persons(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::Period => {
                let page = db.scan_periods(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::Session => {
                let page = db.scan_sessions(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::UserToken => {
                let page = db.scan_user_tokens(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
            ScanTableArg::NitcEvent => {
                let page = db.scan_nitc_events(cursor.clone(), limit).await?;
                (scan_outcomes(page.rows), page.next)
            }
        };

        for row in rows {
            match row {
                Ok(()) => ok += 1,
                Err(msg) => {
                    failed += 1;
                    println!("hydration error: {msg}");
                }
            }
        }

        pages += 1;
        cursor = next;
        if cursor.is_none() {
            break;
        }
        if max_pages.is_some_and(|max| pages >= max) {
            eprintln!("stopping after {pages} page(s); more rows remain");
            break;
        }
    }

    println!("scan complete table={table:?} pages={pages} rows={ok} hydration_errors={failed}");
    Ok(())
}

/// Reduce a hydrated page to per-row success/failure, discarding the records themselves.
fn scan_outcomes<T>(rows: Vec<seslogin::db::Result<T>>) -> Vec<Result<(), String>> {
    rows.into_iter()
        .map(|r| r.map(|_| ()).map_err(|e| e.to_string()))
        .collect()
}
