#!/usr/bin/env python3
"""Removed checks for piece 8 (local vault PINs and biometrics), on the
removed-checks branch only, never for merging: takes out each new check in
the core in turn, runs the tests that should catch it, and puts it back.
`removed-checks.py SHARD SHARDS` runs every SHARDS-th one of `AGAIN` from
SHARD (1 up), from the core's folder, and writes the rows to the job's
summary. The first run's table had every other row; these are the rows its
third shard didn't reach (apt-get timed out), and the two with new tests."""
import os
import subprocess
import sys

CORE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "core")

PIN = ["--lib", "local::tests::pin"]
REM = ["--lib", "local::tests::remembered"]
ACC = ["--lib", "accounts::tests::a_local_vaults_pin_and_an_accounts"]
WALK = ["--features", "ffi,test-hooks", "--test", "local_walk"]
AGENT = ["--test", "agent"]
PINRS = ["--lib", "pin::tests"]

U = "src/local/vault/unlock.rs"
V = "src/local/vault.rs"
R = "src/local/remembered.rs"
A = "src/accounts.rs"
F = "src/ffi.rs"

M = [
    # The PIN.
    ("a PIN made for another header `key` asks for the master password, counting nothing", U,
     "if !kept.made_for(Some(&header.key.to_string())) || header.vault_id != vault_id {",
     "if header.vault_id != vault_id {", PIN),
    ("a header with another vault id asks for the master password, counting nothing", U,
     "if !kept.made_for(Some(&header.key.to_string())) || header.vault_id != vault_id {",
     "if !kept.made_for(Some(&header.key.to_string())) {", PIN),
    ("the PIN's wrapping key has the vault id in it", U,
     "        let whom = For {\n            server: SERVER,\n            user_id: &vault_id,",
     "        let whom = For {\n            server: SERVER,\n            user_id: \"another\",", PIN),
    ("the PIN's server is \"local\"", "src/local/vault/unlock.rs",
     'pub const SERVER: &str = "local";', 'pub const SERVER: &str = "https://local";', PIN),
    ("the PIN's id here is the folder's", U,
     "            user_id: keys.vault_id(),\n            account: self.id.as_str(),",
     "            user_id: keys.vault_id(),\n            account: keys.vault_id(),", PIN),
    ("the kept file says the vault id it was made for", "src/pin.rs",
     "            vault_id: Some(vault_id.to_owned()),", "            vault_id: Some(String::new()),", PIN),
    ("a file without a vault id is no PIN", U,
     "            .filter(|kept| kept.vault_id().is_some())\n", "", PIN),
    ("the count is read before anything is derived", U,
     "        if kept.wrong_tries >= MAX_WRONG_TRIES {\n            let _ = self.remove_pin();\n            return Err(LocalError::Core(Error::PinTurnedOff));\n        }\n        pin::check(pin)",
     "        pin::check(pin)", PIN),
    ("something that can't be a PIN isn't a try", U,
     "        pin::check(pin).map_err(LocalError::Core)?;\n        // 4.", "        // 4.", PIN),
    ("a seal that doesn't open removes the PIN", U,
     "        let Some(record) = record else {\n            let _ = self.remove_pin();",
     "        let Some(record) = record else {", PIN),
    ("the count is written before Argon2id, and a try it can't be written for is refused", U,
     "        self.local\n            .write_choice(&self.id, Choice::Pin, &kept.text())\n            .map_err(LocalError::from)?;\n        // 6.",
     "        let _ = self.local\n            .write_choice(&self.id, Choice::Pin, &kept.text());\n        // 6.", PIN),
    ("the memory is reserved before the count", U,
     "        let memory = record.memory().map_err(LocalError::Core)?;\n        kept.wrong_tries += 1;",
     "        kept.wrong_tries += 1;\n        let _ = self.local.write_choice(&self.id, Choice::Pin, &kept.text());\n        let memory = record.memory().map_err(LocalError::Core)?;", PIN),
    ("the fifth wrong PIN removes it", U,
     "            Ok(Opened::WrongPin) if kept.wrong_tries >= MAX_WRONG_TRIES => {\n                let _ = self.remove_pin();",
     "            Ok(Opened::WrongPin) if kept.wrong_tries >= MAX_WRONG_TRIES => {", PIN),
    ("a right PIN puts the count back before the header's MAC", U,
     "        kept.wrong_tries = 0;\n        let _ = self.local.write_choice(&self.id, Choice::Pin, &kept.text());\n        match whole.open_with_key(&key) {",
     "        match whole.open_with_key(&key) {", PIN),
    ("a PIN the header doesn't take asks for the master password and stays", U,
     "            Err(FileError::Changed) => Err(LocalError::UseMasterPassword { with: A_PIN }),",
     "            Err(FileError::Changed) => {\n                let _ = self.remove_pin();\n                Err(LocalError::UseMasterPassword { with: A_PIN })\n            }", PIN),
    ("a PIN unlock is a session a PIN opened", U,
     "                self.opened(open, body);\n                self.opened_with_pin = true;",
     "                self.opened(open, body);", PIN),
    ("setting one checks the master password", U,
     "        self.check_master_password(typed)?;\n        let keys", "        let keys", PIN),
    ("setting one needs a device that can seal", U,
     "        if !secrets.seals_to_device() {\n            return Err(LocalError::Core(CANT_SEAL));\n        }\n        pin::check(pin).map_err(LocalError::Core)?;\n        self.check_master_password",
     "        pin::check(pin).map_err(LocalError::Core)?;\n        self.check_master_password", PIN),
    ("pin_status says unsupported where the device can't seal", U,
     "        if !secrets.seals_to_device() {\n            PinStatus::Unsupported\n        } else if",
     "        if false {\n            PinStatus::Unsupported\n        } else if", PIN),
    # Biometrics.
    ("biometrics aren't given the key in a session a PIN opened", U,
     "        if self.opened_with_pin {\n            return None;\n        }\n        let key", "        let key", PIN),
    ("locking ends a session a PIN opened", V,
     "        self.typed = None;\n        self.opened_with_pin = false;", "        self.typed = None;", PIN),
    ("a biometric key the header doesn't take is kept, as its hash", U,
     "                self.failed_key = Some(fingerprint(key));\n", "", PIN),
    ("a biometric key the header doesn't take asks for the master password", U,
     "                Err(LocalError::UseMasterPassword { with: method })\n            }\n            Err(why) => Err(why.into()),\n        }\n    }\n\n    /// Whether the master",
     "                Err(LocalError::Missing)\n            }\n            Err(why) => Err(why.into()),\n        }\n    }\n\n    /// Whether the master", PIN),
    ("opening another way lets the failed key's hash go", V,
     "        self.opened_with_pin = false;\n        self.failed_key = None;", "        self.opened_with_pin = false;", PIN),
    # After the master password.
    ("the master password removes a PIN made for another key", U,
     "            if !kept.made_for(Some(&header_key)) || kept.vault_id() != Some(vault_id.as_str()) {",
     "            if kept.vault_id() != Some(vault_id.as_str()) {", PIN),
    ("the master password clears the PIN's count", U,
     "            } else if kept.wrong_tries != 0 {", "            } else if false {", PIN),
    ("the master password marks a failed key that isn't this one out of date", U,
     "            if *failed != *fingerprint(keys.user_key()) {", "            if false {", PIN),
    ("... and only one that isn't this one", U,
     "            if *failed != *fingerprint(keys.user_key()) {", "            if true {", PIN),
    ("the master password takes the failed key before opening lets it go", V,
     "                let failed = self.failed_key.take();\n                self.opened(kept, body);",
     "                self.opened(kept, body);\n                let failed = self.failed_key.take();", PIN),
    ("Accounts removes an out-of-date key after the master password", A,
     "        if stale {\n            let _ = self.remove_local_biometric(id);\n        }", "", AGENT),
    # A new master password, deleting.
    ("a new master password removes the PIN", U,
     "    pub(super) fn after_new_password(&mut self) {\n        let _ = self.remove_pin();",
     "    pub(super) fn after_new_password(&mut self) {", PIN),
    ("a new master password marks the biometric key out of date", U,
     "        let _ = self.remove_pin();\n        self.stale_biometric = true;", "        let _ = self.remove_pin();", PIN),
    ("Accounts removes the biometric key after a new master password", A,
     "        let changed = vault.change_password(current, new);\n        if vault.take_stale_biometric() {",
     "        let changed = vault.change_password(current, new);\n        if false {", AGENT),
    ("deleting removes the biometric key", A,
     "        // Its PIN went with its folder; its biometric key is kept elsewhere.\n        let _ = self.remove_local_biometric(id);\n",
     "", AGENT),
    ("the agent keeps a local vault's key under its id here", A,
     "        crate::agent::Agent::connect(&address, &program, id)",
     "        crate::agent::Agent::connect(&address, &program, \"0e7d1f52-6b84-4c0a-8f93-1d2c3b4a5968\")", AGENT),
    ("the agent's prompt names the vault", A,
     "            .and_then(|mut agent| agent.enroll(key, &name))", "            .and_then(|mut agent| agent.enroll(key, \"\"))", AGENT),
    # Checking it's remembered.
    ("the first check waits 3 days", R,
     "            0 => waited(self.from, FIRST, now),", "            0 => waited(self.from, SECOND, now),", REM),
    ("the second check waits 30 days", R,
     "            1 => waited(self.from, SECOND, now),", "            1 => waited(self.from, FIRST, now),", REM),
    ("there are two checks", R,
     "            _ => false,\n        }\n    }", "            _ => waited(self.from, SECOND, now),\n        }\n    }", REM),
    ("\"Not now\" waits a day", R,
     "self.due_by_dates(now) && self.not_now.is_none_or(|at| waited(at, NOT_NOW, now))",
     "self.due_by_dates(now)", REM),
    ("a clock set back never puts it off", R,
     "    at > now || now - at >= u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)",
     "    now.saturating_sub(at) >= u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)", REM),
    ("only a check that's due is passed", R,
     "        if !kept.due_by_dates(at) {\n            return None;\n        }", "", REM),
    ("passing it puts \"Not now\" away", R,
     "            passed: (kept.passed + 1).min(CHECKS),\n            not_now: None,",
     "            passed: (kept.passed + 1).min(CHECKS),\n            not_now: kept.not_now,", REM),
    ("with no file, the checks start at the master password", R,
     "        let Some(kept) = kept else {\n            return Some(Remembered::started(now));\n        };",
     "        let Some(kept) = kept else {\n            return None;\n        };", REM),
    ("the master password unlock passes it", U,
     "        let _ = self.remembered_after_master_password(SystemTime::now());\n", "", REM),
    ("making a vault starts it", V,
     "        let _ = vault.start_remembered(SystemTime::now());\n        Ok(vault)", "        Ok(vault)", REM),
    ("a new master password starts it again", U,
     "        self.stale_biometric = true;\n        let _ = self.start_remembered(SystemTime::now());",
     "        self.stale_biometric = true;", REM),
    ("setting a PIN starts it where there's none", U,
     "            .map_err(LocalError::from)?;\n        self.start_remembered_if_none();", "            .map_err(LocalError::from)?;", PIN),
    ("turning biometrics on starts it where there's none", U,
     "        let key = self.open.as_ref()?.kept.vault().user_key();\n        self.start_remembered_if_none();",
     "        let key = self.open.as_ref()?.kept.vault().user_key();", REM),
    ("\"Not now\" is kept", U,
     "            Some(kept) => self.keep_remembered(kept.not_now(now)),", "            Some(_) => Ok(()),", REM),
    # The bridge.
    ("pb_pin_set refuses a local vault's id: its password is text", F,
     "    with_app_or(&account, NotLocal::PasswordAsText, |app| {\n        done(app.set_pin(&master_password, &pin))",
     "    with_app_or(&account, NotLocal::NotYet, |app| {\n        done(app.set_pin(&master_password, &pin))", WALK),
    ("pb_pin_status answers for a local vault", F,
     "        if let Some(vault) = accounts.local(&account) {\n            return local_pin_status(vault, &*secrets);\n        }",
     "", WALK),
    ("pb_pin_unlock says pinOn for a local vault", F,
     "                    answer[\"pinOn\"] =\n                        json!(vault.pin_status(&*secrets) == crate::app::PinStatus::On);\n",
     "", WALK),
    ("pb_local_remembered answers due", F,
     "        Some(vault) => json!({ \"ok\": true, \"due\": vault.remembered_due() }),",
     "        Some(_) => json!({ \"ok\": true }),", WALK),
    ("a local refusal says useMasterPassword", F,
     "        LocalError::UseMasterPassword { .. } => answer[\"useMasterPassword\"] = json!(true),\n", "", WALK),
]



def run(test):
    cmd = ["cargo", "test", "-q"] + test
    r = subprocess.run(cmd, cwd=CORE, capture_output=True, text=True)
    out = r.stdout + r.stderr
    failed = [l.split(" ---")[0].strip() for l in out.splitlines() if " --- FAILED" in l]
    return r.returncode, failed, out


AGAIN = [3, 14, 18, 25, 36, 47, 55]
shard, shards = int(sys.argv[1]), int(sys.argv[2])
mine = AGAIN[shard - 1::shards]
rows = []
for i, (what, path, old, new, test) in enumerate(M, start=1):
    if i not in mine:
        continue
    full = os.path.join(CORE, path)
    src = open(full, encoding="utf-8").read()
    n = src.count(old)
    if n != 1:
        result, shown = f"NOT APPLIED (found {n} times)", ""
    else:
        open(full, "w", encoding="utf-8").write(src.replace(old, new))
        try:
            code, failed, out = run(test)
        finally:
            open(full, "w", encoding="utf-8").write(src)
        if code == 0:
            result = "NOT CAUGHT: the tests passed"
        elif failed:
            result = "caught: " + ", ".join(failed)
        else:
            last = [l for l in out.splitlines() if "error" in l.lower()][:2]
            result = "build or run failed: " + " | ".join(last)
        shown = " ".join(test)
    row = f"| {i} | {what} | `{path}` | `{shown}` | {result} |"
    rows.append(row)
    print("REMOVED-CHECK " + row, flush=True)

summary = os.environ.get("GITHUB_STEP_SUMMARY")
if summary:
    with open(summary, "a", encoding="utf-8") as f:
        f.write("| # | Check taken out | Where | Test run | Result |\n|---|---|---|---|---|\n")
        f.write("\n".join(rows) + "\n")
