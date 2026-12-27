use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{
    env,
    io::{Read, Write},
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Rpc {
    pub alerts: crate::alerts::Alerts,
    stream: UnixStream,
    seq: u64,
    pub voice: V,
    pub media: V,
}
impl Rpc {
    pub fn connect(id: &str) -> Result<Self> {
        ensure!(id.parse::<u64>()? > 0, "Invalid app ID");
        let stream = crate::discovery::connect()?;
        Self::start(stream, id)
    }
    pub fn start(stream: UnixStream, id: &str) -> Result<Self> {
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut r = Self {
            stream,
            seq: 0,
            alerts: Default::default(),
            voice: V::Null,
            media: json!({}),
        };
        r.write(0, &json!({"v":1,"client_id":id}))?;
        ensure!(
            r.read(Instant::now() + Duration::from_secs(5))?["evt"] == "READY",
            "Handshake rejected"
        );
        Ok(r)
    }
    fn write(&mut self, op: u32, v: &V) -> Result<()> {
        let body = serde_json::to_vec(v)?;
        self.stream.write_all(&op.to_le_bytes())?;
        self.stream.write_all(&(body.len() as u32).to_le_bytes())?;
        self.stream.write_all(&body)?;
        Ok(())
    }
    fn read(&mut self, end: Instant) -> Result<V> {
        loop {
            self.stream.set_read_timeout(Some(
                end.checked_duration_since(Instant::now())
                    .context("RPC timeout")?,
            ))?;
            let mut header = [0; 8];
            self.stream.read_exact(&mut header)?;
            let op = u32::from_le_bytes(header[..4].try_into()?);
            let len = u32::from_le_bytes(header[4..].try_into()?) as usize;
            ensure!(len <= 8 * 1024 * 1024, "Oversized frame");
            let mut data = vec![0; len];
            self.stream.read_exact(&mut data)?;
            let v: V = serde_json::from_slice(&data)?;
            match op {
                3 => self.write(4, &v)?,
                1 => return Ok(v),
                4 => continue,
                _ => bail!("Discord closed IPC"),
            }
        }
    }
    pub fn call(&mut self, cmd: &str, args: V) -> Result<V> {
        self.seq += 1;
        let nonce = self.seq.to_string();
        let mut request = json!({"cmd":cmd,"args":args,"nonce":nonce});
        if cmd == "SUBSCRIBE" {
            request["evt"] = request["args"].take();
            request["args"] = json!({});
        }
        self.write(1, &request)?;
        let end = Instant::now() + Duration::from_secs(if cmd == "AUTHORIZE" { 120 } else { 4 });
        loop {
            let mut v = self.read(end)?;
            if v["nonce"] == nonce {
                ensure!(
                    v["evt"] != "ERROR",
                    "{cmd} rejected (code {})",
                    v["data"]["code"].as_i64().unwrap_or_default()
                );
                return Ok(v["data"].take());
            }
            match v["evt"].as_str() {
                Some("NOTIFICATION_CREATE") => self.alerts.receive(&v["data"]),
                Some("VOICE_SETTINGS_UPDATE") => self.voice = v["data"].take(),
                Some("VIDEO_STATE_UPDATE") => self.media["video"] = v["data"]["active"].take(),
                Some("SCREENSHARE_STATE_UPDATE") => {
                    self.media["share"] = v["data"]["active"].take()
                }
                _ => {}
            }
        }
    }
    pub fn login() -> Result<Self> {
        let mut account = lookup()?;
        let mut rpc = Self::connect(field(&account, "client_id")?)?;
        if account["expires"].as_u64().unwrap_or_default() <= now() + 90 {
            exchange(&mut account, None)?;
        }
        rpc.call(
            "AUTHENTICATE",
            json!({"access_token":field(&account,"access_token")?}),
        )?;
        if account["alerts"] == true {
            match rpc.call("SUBSCRIBE", json!("NOTIFICATION_CREATE")) {
                Ok(_) => rpc.alerts.subscribed = true,
                Err(e) => eprintln!("Notifications: {e}"),
            }
        }
        for evt in ["VIDEO_STATE_UPDATE", "SCREENSHARE_STATE_UPDATE"] {
            if let Err(e) = rpc.call("SUBSCRIBE", json!(evt)) {
                eprintln!("{evt}: {e}")
            }
        }
        Ok(rpc)
    }
}
fn field<'a>(v: &'a V, k: &str) -> Result<&'a str> {
    v[k].as_str().context("Missing credential. Authorize again")
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn keyring() -> Command {
    Command::new("secret-tool")
}
fn lookup() -> Result<V> {
    let out = keyring()
        .args(["lookup", "application", "io.mef.discord"])
        .output()
        .context("Cannot start secret-tool")?;
    ensure!(
        out.status.success(),
        "Unlock the keyring or authorize Discord"
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}
fn exchange(a: &mut V, code: Option<&str>) -> Result<()> {
    let grant = match code {
        Some(c) => [("grant_type", "authorization_code"), ("code", c)],
        None => [
            ("grant_type", "refresh_token"),
            ("refresh_token", field(a, "refresh_token")?),
        ],
    };
    let mut form = grant.to_vec();
    for k in ["client_id", "client_secret"] {
        form.push((k, field(a, k)?))
    }
    let token: V = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .user_agent("Gridlock Discord/0.2.4")
        .build()?
        .post("https://discord.com/api/v10/oauth2/token")
        .form(&form)
        .send()?
        .error_for_status()?
        .json()?;
    a["access_token"] = json!(field(&token, "access_token")?);
    if token["refresh_token"].is_string() {
        a["refresh_token"] = token["refresh_token"].clone()
    }
    a["expires"] = json!(now() + token["expires_in"].as_u64().context("Missing expiry")?);
    let mut child = keyring()
        .args([
            "store",
            "--label=Gridlock Discord",
            "application",
            "io.mef.discord",
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    serde_json::to_writer(child.stdin.take().unwrap(), a)?;
    ensure!(child.wait()?.success(), "Keyring write failed");
    Ok(())
}
pub fn authorize() -> Result<()> {
    let prompt = |flag: &str, label: &str| -> Result<String> {
        let o = Command::new("kdialog")
            .args(["--title", "Gridlock Discord", flag, label])
            .output()?;
        ensure!(o.status.success(), "Cancelled");
        Ok(String::from_utf8(o.stdout)?.trim().to_owned())
    };
    let id = prompt("--inputbox", "Discord application ID")?;
    let mut rpc = Rpc::connect(&id)?;
    let mut account = json!({"client_id":id,"client_secret":prompt("--password","Application secret (saved in Secret Service)")?});
    let mut scopes = vec!["rpc", "identify", "rpc.voice.read", "rpc.voice.write"];
    if env::args().any(|s| s == "--alerts") {
        scopes.push("rpc.notifications.read");
        account["alerts"] = json!(true);
    }
    if env::args().any(|s| s == "--media") {
        scopes.extend([
            "rpc.video.read",
            "rpc.video.write",
            "rpc.screenshare.read",
            "rpc.screenshare.write",
        ])
    }
    let result = rpc.call("AUTHORIZE", json!({"client_id":id,"scopes":scopes}))?;
    exchange(&mut account, Some(field(&result, "code")?))?;
    eprintln!("Discord credentials saved");
    Ok(())
}
