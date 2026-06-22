use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use rusqlite::{Connection, OpenFlags, Result as SqlResult};

#[derive(Serialize, Deserialize, Debug, Clone)]
struct AttachmentPayload {
    guid: String,
    filename: Option<String>,
    mime_type: Option<String>,
    total_bytes: Option<i64>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct MessagePayload {
    rowid: i64,
    guid: String,
    text: Option<String>,
    date: String, // ISO-8601
    is_from_me: bool,
    sender_id: Option<String>,
    chat_guid: Option<String>,
    chat_name: Option<String>,
    associated_message_guid: Option<String>,
    associated_message_type: Option<i32>,
    attachments: Vec<AttachmentPayload>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct SyncState {
    last_processed_row_id: i64,
}

fn expand_path(path: &str) -> PathBuf {
    if path.starts_with("~/") {
        if let Ok(home) = env::var("HOME") {
            return Path::new(&home).join(&path[2..]);
        }
    }
    PathBuf::from(path)
}

fn get_max_row_id(conn: &Connection) -> SqlResult<i64> {
    conn.query_row("SELECT IFNULL(MAX(ROWID), 0) FROM message", [], |row| row.get(0))
}

fn query_messages(conn: &Connection, since_row_id: i64) -> SqlResult<Vec<MessagePayload>> {
    let mut stmt = conn.prepare(
        "SELECT 
            m.ROWID,
            m.guid,
            m.text,
            m.date,
            m.is_from_me,
            h.id AS sender_id,
            c.guid AS chat_guid,
            c.display_name AS chat_name,
            m.associated_message_guid,
            m.associated_message_type
         FROM message m
         LEFT JOIN handle h ON m.handle_id = h.ROWID
         LEFT JOIN chat_message_join cmj ON m.ROWID = cmj.message_id
         LEFT JOIN chat c ON cmj.chat_id = c.ROWID
         WHERE m.ROWID > ?1
         ORDER BY m.ROWID ASC"
    )?;

    let message_rows = stmt.query_map([since_row_id], |row| {
        let rowid: i64 = row.get(0)?;
        let guid: String = row.get(1)?;
        let text: Option<String> = row.get(2)?;
        let date_val: i64 = row.get(3)?;
        let is_from_me: i64 = row.get(4)?;
        let sender_id: Option<String> = row.get(5)?;
        let chat_guid: Option<String> = row.get(6)?;
        let chat_name: Option<String> = row.get(7)?;
        let associated_message_guid: Option<String> = row.get(8)?;
        let associated_message_type: Option<i32> = row.get(9)?;

        // Apple Epoch: Jan 1, 2001 UTC is 978307200 seconds since Unix Epoch
        // date_val is usually in nanoseconds in modern macOS, but check scale
        let (sec, nsec) = if date_val > 1_000_000_000_000 {
            let seconds = date_val / 1_000_000_000;
            let nanos = date_val % 1_000_000_000;
            (seconds, nanos as u32)
        } else {
            (date_val, 0)
        };
        let unix_secs = 978307200 + sec;
        let date_str = chrono::DateTime::from_timestamp(unix_secs, nsec)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default();

        Ok(MessagePayload {
            rowid,
            guid,
            text,
            date: date_str,
            is_from_me: is_from_me != 0,
            sender_id,
            chat_guid,
            chat_name,
            associated_message_guid,
            associated_message_type,
            attachments: Vec::new(),
        })
    })?;

    let mut messages = Vec::new();
    for msg_res in message_rows {
        let mut msg = msg_res?;
        // Query attachments for this message
        let mut attach_stmt = conn.prepare(
            "SELECT 
                a.guid,
                a.filename,
                a.mime_type,
                a.total_bytes
             FROM message_attachment_join maj
             JOIN attachment a ON maj.attachment_id = a.ROWID
             WHERE maj.message_id = ?1"
        )?;
        let attach_rows = attach_stmt.query_map([msg.rowid], |row| {
            Ok(AttachmentPayload {
                guid: row.get(0)?,
                filename: row.get(1)?,
                mime_type: row.get(2)?,
                total_bytes: row.get(3)?,
            })
        })?;

        for attach_res in attach_rows {
            msg.attachments.push(attach_res?);
        }
        messages.push(msg);
    }

    Ok(messages)
}

fn upload_messages(
    payload: &[MessagePayload],
    worker_url: &str,
    client_id: &str,
    client_secret: &str,
) -> Result<(), String> {
    let mut attempts = 0;
    let max_attempts = 3;
    let mut delay = Duration::from_millis(500);

    loop {
        attempts += 1;
        let mut req = ureq::post(worker_url)
            .set("Content-Type", "application/json");

        if !client_id.is_empty() {
            req = req.set("CF-Access-Client-Id", client_id);
        }
        if !client_secret.is_empty() {
            req = req.set("CF-Access-Client-Secret", client_secret);
        }

        match req.send_json(&payload) {
            Ok(res) => {
                if res.status() >= 200 && res.status() < 300 {
                    return Ok(());
                } else {
                    eprintln!(
                        "Worker sync attempt {}/{} failed with HTTP status: {}",
                        attempts, max_attempts, res.status()
                    );
                }
            }
            Err(err) => {
                eprintln!(
                    "Worker sync attempt {}/{} network error: {:?}",
                    attempts, max_attempts, err
                );
            }
        }

        if attempts >= max_attempts {
            break;
        }
        std::thread::sleep(delay);
        delay *= 2; // exponential backoff
    }

    Err(format!("Failed to upload messages to Worker after {} attempts", max_attempts))
}

fn upload_to_gas(
    payload: &[MessagePayload],
    gas_url: &str,
) -> Result<(), String> {
    let mut attempts = 0;
    let max_attempts = 3;
    let mut delay = Duration::from_millis(500);

    loop {
        attempts += 1;
        let req = ureq::post(gas_url)
            .set("Content-Type", "application/json");

        match req.send_json(&payload) {
            Ok(res) => {
                if res.status() >= 200 && res.status() < 300 {
                    return Ok(());
                } else {
                    eprintln!(
                        "GAS sync attempt {}/{} failed with HTTP status: {}",
                        attempts, max_attempts, res.status()
                    );
                }
            }
            Err(err) => {
                eprintln!(
                    "GAS sync attempt {}/{} network error: {:?}",
                    attempts, max_attempts, err
                );
            }
        }

        if attempts >= max_attempts {
            break;
        }
        std::thread::sleep(delay);
        delay *= 2; // exponential backoff
    }

    Err(format!("Failed to upload messages to GAS after {} attempts", max_attempts))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Get configurations from environment variables
    let test_mode = env::var("TEST_MODE")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);

    let db_path_str = env::var("CHAT_DB_PATH").unwrap_or_else(|_| "~/Library/Messages/chat.db".to_string());
    let db_path = expand_path(&db_path_str);

    let state_path_str = env::var("STATE_FILE_PATH").unwrap_or_else(|_| "~/.config/imessage-sync/state.json".to_string());
    let state_path = expand_path(&state_path_str);

    let worker_url = env::var("WORKER_URL").unwrap_or_default();
    let cf_client_id = env::var("CF_ACCESS_CLIENT_ID").unwrap_or_default();
    let cf_client_secret = env::var("CF_ACCESS_CLIENT_SECRET").unwrap_or_default();
    let gas_url = env::var("GAS_URL").unwrap_or_default();

    if !test_mode && worker_url.is_empty() && gas_url.is_empty() {
        return Err("Either WORKER_URL or GAS_URL environment variable is required unless TEST_MODE=true is set".into());
    }

    println!("Starting iMessage sync...");
    println!("Database path: {:?}", db_path);
    println!("State path: {:?}", state_path);
    if test_mode {
        println!("Running in TEST_MODE (payloads printed to stdout)");
    } else {
        if !worker_url.is_empty() {
            println!("Worker URL: {}", worker_url);
        }
        if !gas_url.is_empty() {
            println!("GAS URL: {}", gas_url);
        }
    }

    // 2. Open chat.db in read-only mode
    // SQLITE_OPEN_READ_ONLY prevents write locks.
    // SQLITE_OPEN_NO_MUTEX allows multi-threaded/concurrent reads without internal locks.
    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    // 3. Load or initialize sync state
    let state_exists = state_path.exists();
    let mut state = if state_exists {
        let content = fs::read_to_string(&state_path)?;
        serde_json::from_str::<SyncState>(&content)?
    } else {
        // First run logic: Sync nothing, just record current max rowid
        let max_id = get_max_row_id(&conn)?;
        println!("Initial run: creating state file and recording current max row_id: {}", max_id);
        
        // Ensure parent directory exists
        if let Some(parent) = state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        
        let initial_state = SyncState {
            last_processed_row_id: max_id,
        };
        fs::write(&state_path, serde_json::to_string_pretty(&initial_state)?)?;
        println!("State initialized. Future messages will be processed.");
        return Ok(());
    };

    // 4. Query new messages since last sync
    let new_messages = query_messages(&conn, state.last_processed_row_id)?;
    if new_messages.is_empty() {
        println!("No new messages to sync.");
        return Ok(());
    }

    println!("Found {} new messages to sync.", new_messages.len());

    // 5. Upload or print
    if test_mode {
        println!("=== SYNCED MESSAGES PAYLOAD ===");
        println!("{}", serde_json::to_string_pretty(&new_messages)?);
        println!("===============================");
    } else {
        if !worker_url.is_empty() {
            println!("Uploading to Cloudflare Worker...");
            upload_messages(&new_messages, &worker_url, &cf_client_id, &cf_client_secret)?;
            println!("Successfully uploaded {} messages to Worker.", new_messages.len());
        }
        if !gas_url.is_empty() {
            println!("Uploading to Google Apps Script...");
            upload_to_gas(&new_messages, &gas_url)?;
            println!("Successfully uploaded {} messages to Google Apps Script.", new_messages.len());
        }
    }

    // 6. Update local state
    if let Some(last_msg) = new_messages.last() {
        state.last_processed_row_id = last_msg.rowid;
        fs::write(&state_path, serde_json::to_string_pretty(&state)?)?;
        println!("State file updated. Last processed rowid: {}", state.last_processed_row_id);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_mock_db() -> SqlResult<Connection> {
        let conn = Connection::open_in_memory()?;

        conn.execute(
            "CREATE TABLE message (
                ROWID INTEGER PRIMARY KEY AUTOINCREMENT,
                guid TEXT NOT NULL,
                text TEXT,
                date INTEGER,
                is_from_me INTEGER,
                handle_id INTEGER,
                associated_message_guid TEXT,
                associated_message_type INTEGER
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE handle (
                ROWID INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE chat (
                ROWID INTEGER PRIMARY KEY AUTOINCREMENT,
                guid TEXT NOT NULL,
                display_name TEXT
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE chat_message_join (
                chat_id INTEGER,
                message_id INTEGER
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE attachment (
                ROWID INTEGER PRIMARY KEY AUTOINCREMENT,
                guid TEXT NOT NULL,
                filename TEXT,
                mime_type TEXT,
                total_bytes INTEGER
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE message_attachment_join (
                message_id INTEGER,
                attachment_id INTEGER
            )",
            [],
        )?;

        // Seed handle and chat
        conn.execute("INSERT INTO handle (ROWID, id) VALUES (1, '+1234567890')", [])?;
        conn.execute("INSERT INTO handle (ROWID, id) VALUES (2, 'alice@example.com')", [])?;
        conn.execute("INSERT INTO chat (ROWID, guid, display_name) VALUES (1, 'iMessage;-;+1234567890', 'Bob')", [])?;
        conn.execute("INSERT INTO chat (ROWID, guid, display_name) VALUES (2, 'chat1234567890', 'Family Group')", [])?;

        // Seed messages
        conn.execute(
            "INSERT INTO message (ROWID, guid, text, date, is_from_me, handle_id) 
             VALUES (1, 'guid1', 'Hello Bob!', 803832000000000000, 1, 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO message (ROWID, guid, text, date, is_from_me, handle_id) 
             VALUES (2, 'guid2', 'Hey there!', 803832100000000000, 0, 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO message (ROWID, guid, text, date, is_from_me, handle_id) 
             VALUES (3, 'guid3', 'Attached a file', 803832200000000000, 0, 2)",
            [],
        )?;

        conn.execute("INSERT INTO chat_message_join (chat_id, message_id) VALUES (1, 1)", [])?;
        conn.execute("INSERT INTO chat_message_join (chat_id, message_id) VALUES (1, 2)", [])?;
        conn.execute("INSERT INTO chat_message_join (chat_id, message_id) VALUES (2, 3)", [])?;

        // Seed attachment
        conn.execute(
            "INSERT INTO attachment (ROWID, guid, filename, mime_type, total_bytes) 
             VALUES (1, 'attach_guid1', '~/Downloads/rust-logo.png', 'image/png', 2048)",
            [],
        )?;
        conn.execute("INSERT INTO message_attachment_join (message_id, attachment_id) VALUES (3, 1)", [])?;

        Ok(conn)
    }

    #[test]
    fn test_get_max_row_id() -> Result<(), Box<dyn std::error::Error>> {
        let conn = setup_mock_db()?;
        let max_id = get_max_row_id(&conn)?;
        assert_eq!(max_id, 3);
        Ok(())
    }

    #[test]
    fn test_query_messages() -> Result<(), Box<dyn std::error::Error>> {
        let conn = setup_mock_db()?;
        
        // Query since rowid 0 (should return all 3)
        let messages = query_messages(&conn, 0)?;
        assert_eq!(messages.len(), 3);

        // Verify message 1
        assert_eq!(messages[0].rowid, 1);
        assert_eq!(messages[0].guid, "guid1");
        assert_eq!(messages[0].text.as_deref(), Some("Hello Bob!"));
        assert_eq!(messages[0].is_from_me, true);
        assert_eq!(messages[0].sender_id.as_deref(), Some("+1234567890"));
        assert_eq!(messages[0].chat_guid.as_deref(), Some("iMessage;-;+1234567890"));
        assert_eq!(messages[0].chat_name.as_deref(), Some("Bob"));
        assert_eq!(messages[0].attachments.len(), 0);

        // Verify message 3 (with attachment)
        assert_eq!(messages[2].rowid, 3);
        assert_eq!(messages[2].guid, "guid3");
        assert_eq!(messages[2].sender_id.as_deref(), Some("alice@example.com"));
        assert_eq!(messages[2].chat_name.as_deref(), Some("Family Group"));
        assert_eq!(messages[2].attachments.len(), 1);
        assert_eq!(messages[2].attachments[0].guid, "attach_guid1");
        assert_eq!(messages[2].attachments[0].filename.as_deref(), Some("~/Downloads/rust-logo.png"));
        assert_eq!(messages[2].attachments[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(messages[2].attachments[0].total_bytes, Some(2048));

        // Query since rowid 1 (should return messages 2 and 3)
        let messages_since_1 = query_messages(&conn, 1)?;
        assert_eq!(messages_since_1.len(), 2);
        assert_eq!(messages_since_1[0].rowid, 2);
        assert_eq!(messages_since_1[1].rowid, 3);

        Ok(())
    }
}
