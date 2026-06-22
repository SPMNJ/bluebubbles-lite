// Google Apps Script Web App
// Set up to receive POST requests (Rust sync) and GET requests (iOS Shortcuts)

// Global map to store resolved contact names: key (phone or email) -> name
var contactMap = {};
var contactCache = {};
var contactsLoaded = false;

function doPost(e) {
  try {
    var sheet = getOrCreateSheet();
    var messages = JSON.parse(e.postData.contents);
    
    if (!Array.isArray(messages)) {
      return errorResponse("Payload must be an array of messages");
    }
    
    // Get the last appended ROWID to ignore duplicates (since ROWIDs are monotonically increasing)
    var lastRow = sheet.getLastRow();
    var lastRowId = 0;
    if (lastRow > 1) {
      lastRowId = Number(sheet.getRange(lastRow, 1).getValue()) || 0;
    }
    
    var appendedCount = 0;
    for (var i = 0; i < messages.length; i++) {
      var msg = messages[i];
      
      if (Number(msg.rowid) <= lastRowId) {
        continue; // Skip duplicate
      }
      
      // Serialize attachments to a JSON string or keep it empty
      var attachmentsStr = "";
      if (msg.attachments && msg.attachments.length > 0) {
        attachmentsStr = JSON.stringify(msg.attachments);
      }
      
      sheet.appendRow([
        msg.rowid,
        msg.guid,
        msg.date,
        msg.is_from_me ? "TRUE" : "FALSE",
        msg.sender_id || "",
        msg.chat_guid || "",
        msg.chat_name || "",
        msg.text || "",
        msg.associated_message_guid || "",
        msg.associated_message_type !== null && msg.associated_message_type !== undefined ? msg.associated_message_type : "",
        attachmentsStr
      ]);
      appendedCount++;
    }
    
    return successResponse("Processed " + messages.length + " messages. Appended " + appendedCount + " new messages.");
  } catch (err) {
    return errorResponse(err.toString());
  }
}

function doGet(e) {
  try {
    var sheet = getOrCreateSheet();
    var lastRow = sheet.getLastRow();
    
    if (lastRow <= 1) {
      return ContentService.createTextOutput("No messages found.")
        .setMimeType(ContentService.MimeType.TEXT);
    }
    
    // Load all Google contacts into the lookup map (via People API Advanced Service)
    loadContacts();
    
    // Read all message rows (skipping the header)
    var range = sheet.getRange(2, 1, lastRow - 1, 11);
    var values = range.getValues();
    
    // Group messages by chat name/guid
    var chats = {};
    for (var i = 0; i < values.length; i++) {
      var row = values[i];
      
      var rawChatName = row[6] || row[5] || "Unknown Chat"; // Chat Name or Chat GUID
      var chatName = rawChatName;
      
      // If the chat name is a phone number or email, attempt to resolve it to a contact name
      if (isPhoneNumberOrEmail(rawChatName)) {
        chatName = getContactName(rawChatName);
      }
      
      var senderId = row[4] || "";
      var sender = row[3] === "TRUE" ? "Me" : getContactName(senderId);
      var text = row[7] || "";
      var dateStr = row[2] || "";
      
      // Parse attachments if present
      var attachmentsInfo = "";
      if (row[10]) {
        try {
          var attachments = JSON.parse(row[10]);
          if (attachments && attachments.length > 0) {
            var files = attachments.map(function(a) { 
              return a.filename ? a.filename.split('/').pop() : "Unnamed attachment"; 
            });
            attachmentsInfo = " [Attached: " + files.join(", ") + "]";
          }
        } catch (ex) {
          // Ignore JSON parsing errors for legacy rows
        }
      }
      
      // Format timestamp for display (simplify ISO-8601 if needed)
      var timeFormatted = dateStr;
      if (dateStr.indexOf("T") !== -1) {
        timeFormatted = dateStr.split("T")[1].substring(0, 5); // HH:MM
      }
      
      if (!chats[chatName]) {
        chats[chatName] = [];
      }
      chats[chatName].push("[" + timeFormatted + "] " + sender + ": " + text + attachmentsInfo);
    }
    
    // Format output grouped by chats
    var outputText = "";
    for (var chat in chats) {
      outputText += "--- Chat: " + chat + " ---\n";
      outputText += chats[chat].join("\n") + "\n\n";
    }
    
    return ContentService.createTextOutput(outputText.trim())
      .setMimeType(ContentService.MimeType.TEXT);
      
  } catch (err) {
    return ContentService.createTextOutput("Error: " + err.toString())
      .setMimeType(ContentService.MimeType.TEXT);
  }
}

// Resets the sheet by clearing all messages and keeping only the header row
function resetSheet() {
  try {
    var sheet = getOrCreateSheet();
    var lastRow = sheet.getLastRow();
    if (lastRow > 1) {
      sheet.deleteRows(2, lastRow - 1);
      console.log("Sheet reset successfully. Cleared " + (lastRow - 1) + " messages.");
    } else {
      console.log("Sheet is already empty.");
    }
  } catch (err) {
    console.log("Error resetting sheet: " + err.toString());
  }
}

// Check if a string looks like a phone number or email address
function isPhoneNumberOrEmail(str) {
  if (!str) return false;
  str = String(str); // Force string conversion
  if (str.indexOf("@") !== -1) return true;
  // Strip common phone formatting characters and check if the result is numeric
  var stripped = str.replace(/[-+() ]/g, "");
  return /^\d+$/.test(stripped);
}

// Fetch all Google connections and map emails, raw numbers, and clean numbers to names
function loadContacts() {
  if (contactsLoaded) return;
  try {
    var nextPageToken = '';
    do {
      // Calls Google People API connections endpoint
      var response = People.People.Connections.list('people/me', {
        personFields: 'names,phoneNumbers,emailAddresses',
        pageSize: 1000,
        pageToken: nextPageToken
      });
      
      var connections = response.connections;
      if (connections) {
        for (var i = 0; i < connections.length; i++) {
          var person = connections[i];
          var name = '';
          if (person.names && person.names.length > 0) {
            name = person.names[0].displayName || '';
          }
          
          if (!name) continue;
          
          // Map phone numbers
          if (person.phoneNumbers) {
            for (var j = 0; j < person.phoneNumbers.length; j++) {
              var phone = person.phoneNumbers[j].value;
              if (phone) {
                // Map raw formatted number as saved
                contactMap[phone] = name;
                
                // Map clean numeric digits
                var clean = phone.replace(/[^0-9]/g, "");
                if (clean) {
                  contactMap[clean] = name;
                  // Map the last 10 digits to match formatted numbers that lack country codes
                  if (clean.length > 10) {
                    contactMap[clean.substring(clean.length - 10)] = name;
                  }
                }
              }
            }
          }
          
          // Map emails
          if (person.emailAddresses) {
            for (var k = 0; k < person.emailAddresses.length; k++) {
              var email = person.emailAddresses[k].value;
              if (email) {
                contactMap[email.toLowerCase()] = name;
              }
            }
          }
        }
      }
      nextPageToken = response.nextPageToken;
    } while (nextPageToken);
    contactsLoaded = true;
  } catch (err) {
    // Log error to Stackdriver, but allow script execution fallback
    console.log("Error loading connections from People API: " + err);
  }
}

// Maps email/phone number to contact names
function getContactName(senderId) {
  if (!senderId) return "Unknown";
  if (senderId === "Me") return "Me";
  
  senderId = String(senderId); // Force string conversion
  
  // Return cached result if already looked up during this request
  if (contactCache[senderId]) {
    return contactCache[senderId];
  }
  
  var resolvedName = senderId;
  
  if (senderId.indexOf("@") !== -1) {
    var emailKey = senderId.toLowerCase();
    if (contactMap[emailKey]) {
      resolvedName = contactMap[emailKey];
    }
  } else {
    var clean = senderId.replace(/[^0-9]/g, "");
    if (clean) {
      // 1. Try matching the exact cleaned number
      if (contactMap[clean]) {
        resolvedName = contactMap[clean];
      }
      // 2. Try matching the last 10 digits (removes country codes)
      else if (clean.length >= 10) {
        var last10 = clean.substring(clean.length - 10);
        if (contactMap[last10]) {
          resolvedName = contactMap[last10];
        }
      }
      // 3. Try matching the raw senderId as fallback
      else if (contactMap[senderId]) {
        resolvedName = contactMap[senderId];
      }
    }
  }
  
  contactCache[senderId] = resolvedName;
  return resolvedName;
}

function getOrCreateSheet() {
  var ss = SpreadsheetApp.getActiveSpreadsheet();
  var sheet = ss.getActiveSheet();
  
  // If the sheet is completely empty, set up headers
  if (sheet.getLastRow() === 0) {
    sheet.appendRow([
      "ROWID",
      "GUID",
      "Date",
      "Is From Me",
      "Sender ID",
      "Chat GUID",
      "Chat Name",
      "Text",
      "Associated Message GUID",
      "Associated Message Type",
      "Attachments"
    ]);
    // Freeze header row
    sheet.setFrozenRows(1);
  }
  return sheet;
}

function successResponse(msg) {
  return ContentService.createTextOutput(JSON.stringify({ status: "success", message: msg }))
    .setMimeType(ContentService.MimeType.JSON);
}

function errorResponse(err) {
  return ContentService.createTextOutput(JSON.stringify({ status: "error", error: err }))
    .setMimeType(ContentService.MimeType.JSON);
}
