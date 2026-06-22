use rusqlite::{Connection, Result};
use std::env;
use std::fs;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: create_mock_db <db_path>");
        std::process::exit(1);
    }

    let db_path = &args[1];
    if Path::new(db_path).exists() {
        fs::remove_file(db_path).unwrap();
    }

    let conn = Connection::open(db_path)?;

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

    conn.execute("INSERT INTO chat_message_join (chat_id, message_id) VALUES (1, 1)", [])?;
    conn.execute("INSERT INTO chat_message_join (chat_id, message_id) VALUES (1, 2)", [])?;

    println!("Mock SQLite database created successfully at: {}", db_path);
    Ok(())
}
