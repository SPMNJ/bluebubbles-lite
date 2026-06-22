# iMessage Sync to Google Sheets & Cloudflare Workers

A high-performance, battery-efficient macOS background service written in Rust that monitors `chat.db` modifications, extracts new incoming messages, and syncs them to a Google Sheet (via Google Apps Script) and/or a Cloudflare Worker.

Designed to format iMessage contexts dynamically (grouped by chat and resolved against your Google Contacts) for ingestion into iOS Shortcuts or AI summarizing agents.

---

## Architecture Overview

```mermaid
graph TD
    A[macOS Messages] -->|Modifies| B[chat.db-wal]
    C[launchd Daemon] -->|Triggers on modification| D[imessage-sync CLI]
    D -->|Reads new rows since last ROWID| E[~/.config/imessage-sync/state.json]
    D -->|POST JSON payload| F[Google Apps Script]
    D -->|POST JSON payload| G[Cloudflare Worker]
    F -->|Deduplicates & Appends| H[Google Sheets]
    I[iOS Shortcuts / iPhone] -->|GET formatted text| F
```

---

## Configuration & Environment Variables

The Rust client uses the following environment variables:

| Variable | Description | Default |
| :--- | :--- | :--- |
| `TEST_MODE` | Set to `true` to dry-run (prints sync payload to stdout without uploading). | `false` |
| `CHAT_DB_PATH` | Path to the macOS Messages database. | `~/Library/Messages/chat.db` |
| `STATE_FILE_PATH` | Path to store the sync pointer state file. | `~/.config/imessage-sync/state.json` |
| `WORKER_URL` | Cloudflare Worker endpoint. | *Optional* |
| `CF_ACCESS_CLIENT_ID` | Cloudflare Access Client ID (if behind Access). | *Optional* |
| `CF_ACCESS_CLIENT_SECRET` | Cloudflare Access Client Secret (if behind Access). | *Optional* |
| `GAS_URL` | Google Apps Script Web App URL. | *Optional* |

*Note: When not in `TEST_MODE`, at least one of `WORKER_URL` or `GAS_URL` must be set. If both are set, it will upload to both sequentially.*

---

## Google Apps Script Setup (Google Sheets + Contacts Integration)

The script is located in [code.js](code.js). It appends incoming messages to a Google Sheet and formats GET requests grouped by chat context, resolving phone numbers to Google Contacts names using the People API.

### Setup Instructions:

1. **Create a Google Sheet**:
   - Create a new empty spreadsheet at [Google Sheets](https://sheets.google.com).
2. **Open Apps Script Editor**:
   - Go to **Extensions** -> **Apps Script**.
3. **Paste the Script**:
   - Replace the default code with the contents of [code.js](code.js).
4. **Enable the People API Advanced Service**:
   - In the Apps Script editor, click the **+ (plus)** icon next to **Services** in the left sidebar.
   - Search for **People API**, select it, and click **Add**.
5. **Configure OAuth Scopes**:
   - Click the gear icon (**Project Settings**) on the left sidebar.
   - Check **Show "appsscript.json" manifest file in editor**.
   - Go back to the editor, open `appsscript.json`, and replace its content with:
     ```json
     {
       "timeZone": "America/New_York",
       "dependencies": {
         "enabledAdvancedServices": [
           {
             "userSymbol": "People",
             "version": "v1",
             "serviceId": "peopleapi"
           }
         ]
       },
       "exceptionLogging": "STACKDRIVER",
       "runtimeVersion": "V8",
       "webapp": {
         "executeAs": "USER_DEPLOYING",
         "access": "ANYONE_ANONYMOUS"
       },
       "oauthScopes": [
         "https://www.googleapis.com/auth/contacts.readonly",
         "https://www.googleapis.com/auth/spreadsheets"
       ]
     }
     ```
6. **Deploy as Web App**:
   - Click **Deploy** -> **New deployment**.
   - Select **Web app** as the type.
   - Execute as: **Me** (your Google account).
   - Who has access: **Anyone**.
   - Click **Deploy** and complete the authorization prompts.
   - Copy the **Web App URL**.
7. **Configure the Environment**:
   - Add the variable `GAS_URL=your_deployed_web_app_url` to your environment variables (or update your launchd plist template).

### Resetting the Spreadsheet

If your spreadsheet grows too large or you want to wipe the sync history:
- Select the `resetSheet` function from the dropdown menu at the top of the Google Apps Script editor and click **Run**. It will delete all rows except the header.
- To automate this, click **Triggers** (the alarm clock icon) in the left sidebar, click **Add Trigger**, and configure the `resetSheet` function to run on a time-driven schedule (e.g., daily or weekly at midnight).

---

## Building and Running locally

### 1. Compile the Release Binary
```bash
cargo build --release
```
The compiled executable will be located at `target/release/imessage-sync`.

### 2. Verify in Test Mode
```bash
TEST_MODE=true \
CHAT_DB_PATH=~/Library/Messages/chat.db \
STATE_FILE_PATH=~/.config/imessage-sync/state.json \
./target/release/imessage-sync
```

---

## Deploying as a macOS Daemon (`launchd`)

To run this tool automatically in the background whenever your messages database updates:

1. Copy the plist template:
   ```bash
   cp imessage-sync.plist.template ~/Library/LaunchAgents/com.user.imessage-sync.plist
   ```
2. Open the plist file and update:
   - The absolute path to the binary (`/Users/YOUR_USERNAME/git/bluebubbles-lite/target/release/imessage-sync`).
   - Your environment variables (`GAS_URL`, `WORKER_URL`, etc.).
   - Make sure `TEST_MODE` is set to `false`.
3. Load the daemon:
   ```bash
   launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.user.imessage-sync.plist
   ```
4. Verify execution logs:
   - Output log: `~/.config/imessage-sync/stdout.log`
   - Error log: `~/.config/imessage-sync/stderr.log`
