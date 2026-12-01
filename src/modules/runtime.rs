//! QuickJS runtime for `.arch` modules (spec v1, ArchiveTune style).
//!
//! - CommonJS shim (`module.exports`)
//! - Host API: fetch/Headers/URL/atob/btoa/TextEncoder/Decoder/console/setTimeout/AbortController
//! - fetch is synchronous (blocking) — `await fetch(...)` still works because awaiting
//!   a non-Promise returns the value; `async` functions are drained via `Promise::finish`.

use anyhow::{bail, Context, Result};
use rquickjs::{Context as JsContext, Function, Runtime, Value};
use std::collections::HashMap;
use std::time::Duration;

// ---------- JS prelude ----------

const PRELUDE: &str = r#"
(function() {
  // ---- console ----
  if (typeof console === 'undefined') { globalThis.console = {}; }
  ['log','info','warn','error','debug'].forEach(function(k){
    if (typeof console[k] !== 'function') {
      console[k] = function(){ try { __hostLog(k, Array.prototype.map.call(arguments, String).join(' ')); } catch(e){} };
    }
  });

  // ---- atob / btoa (delegated to Rust) ----
  if (typeof __hostB64Encode === 'function' && typeof btoa === 'undefined') {
    globalThis.btoa = function(s){ return __hostB64Encode(String(s)); };
  }
  if (typeof __hostB64Decode === 'function' && typeof atob === 'undefined') {
    globalThis.atob = function(s){ return __hostB64Decode(String(s)); };
  }

  // ---- TextEncoder / TextDecoder (UTF-8, no ArrayBuffer for simplicity) ----
  if (typeof TextEncoder === 'undefined') {
    globalThis.TextEncoder = function(){};
    TextEncoder.prototype.encode = function(s){
      s = String(s);
      var utf8 = unescape(encodeURIComponent(s));
      var arr = [];
      for (var i=0;i<utf8.length;i++) arr.push(utf8.charCodeAt(i) & 0xFF);
      return arr;
    };
    TextEncoder.prototype.encoding = 'utf-8';
  }
  if (typeof TextDecoder === 'undefined') {
    globalThis.TextDecoder = function(){};
    TextDecoder.prototype.decode = function(input){
      if (typeof input === 'string') return input;
      var bin = '';
      if (input && input.length != null) {
        for (var i=0;i<input.length;i++) bin += String.fromCharCode(input[i] & 0xFF);
      }
      try { return decodeURIComponent(escape(bin)); } catch(e){ return bin; }
    };
  }

  // ---- Headers ----
  if (typeof Headers === 'undefined') {
    globalThis.Headers = function(init){
      this._m = {};
      var self = this;
      function setOne(k,v){ self._m[String(k).toLowerCase()] = String(v); }
      if (init) {
        if (Array.isArray(init)) { init.forEach(function(p){ setOne(p[0], p[1]); }); }
        else if (typeof init === 'object') { Object.keys(init).forEach(function(k){ setOne(k, init[k]); }); }
      }
    };
    Headers.prototype.get = function(k){ var v = this._m[String(k).toLowerCase()]; return v === undefined ? null : v; };
    Headers.prototype.set = function(k,v){ this._m[String(k).toLowerCase()] = String(v); };
    Headers.prototype.append = function(k,v){ var kk=String(k).toLowerCase(); var cur=this._m[kk]; this._m[kk]= cur===undefined? String(v): cur+', '+String(v); };
    Headers.prototype.has = function(k){ return String(k).toLowerCase() in this._m; };
    Headers.prototype.delete = function(k){ delete this._m[String(k).toLowerCase()]; };
    Headers.prototype.entries = function(){ var self=this; return Object.keys(this._m).map(function(k){ return [k, self._m[k]]; }); };
    Headers.prototype.keys = function(){ return Object.keys(this._m); };
    Headers.prototype.forEach = function(cb){ var self=this; Object.keys(this._m).forEach(function(k){ cb(self._m[k], k); }); };
  }

  // ---- URL / URLSearchParams (minimal, enough for providers) ----
  if (typeof URLSearchParams === 'undefined') {
    globalThis.URLSearchParams = function(init){
      this._p = [];
      var self=this;
      if (typeof init === 'string') {
        var s = init.charAt(0)==='?'? init.slice(1): init;
        s.split('&').forEach(function(pair){ if(!pair) return; var kv=pair.split('='); self._p.push([decodeURIComponent(kv[0]||''), decodeURIComponent(kv[1]||'')]); });
      } else if (init && typeof init === 'object') {
        if (Array.isArray(init)) { init.forEach(function(p){ self._p.push([String(p[0]), String(p[1])]); }); }
        else { Object.keys(init).forEach(function(k){ self._p.push([k, String(init[k])]); }); }
      }
    };
    URLSearchParams.prototype.append = function(k,v){ this._p.push([String(k), String(v)]); };
    URLSearchParams.prototype.set = function(k,v){ var kk=String(k); this._p=this._p.filter(function(p){return p[0]!==kk;}); this._p.push([kk,String(v)]); };
    URLSearchParams.prototype.get = function(k){ k=String(k); for(var i=0;i<this._p.length;i++) if(this._p[i][0]===k) return this._p[i][1]; return null; };
    URLSearchParams.prototype.has = function(k){ return this.get(k)!==null; };
    URLSearchParams.prototype.toString = function(){ return this._p.map(function(p){return encodeURIComponent(p[0])+'='+encodeURIComponent(p[1]);}).join('&'); };
  }

  if (typeof URL === 'undefined' || typeof __hostUrlParse === 'function') {
    try {
      var TestOK = (typeof URL !== 'undefined');
      if (!TestOK || typeof __hostUrlParse === 'function') {
        var NativeURL = TestOK ? URL : null;
        globalThis.URL = function(url, base){
          var raw;
          try { raw = __hostUrlParse(String(url), base==null?null:String(base)); }
          catch(e){ if (NativeURL) return new NativeURL(url, base); throw e; }
          var o = JSON.parse(raw);
          if (o.__error) throw new Error(o.__error);
          this.href = o.href; this.protocol=o.protocol; this.host=o.host;
          this.hostname=o.hostname; this.port=o.port; this.pathname=o.pathname;
          this.search=o.search; this.hash=o.hash; this.origin=o.origin;
          this.searchParams = new URLSearchParams(o.search);
        };
      }
    } catch(e){}
  }

  // ---- AbortController ----
  if (typeof AbortController === 'undefined') {
    globalThis.AbortController = function(){ this.signal = { aborted: false }; };
    AbortController.prototype.abort = function(){ this.signal.aborted = true; };
  }

  // ---- Blob / FormData (minimal) ----
  if (typeof Blob === 'undefined') {
    globalThis.Blob = function(parts, opts){ this._parts = parts||[]; this.type=(opts&&opts.type)||''; };
  }
  if (typeof FormData === 'undefined') {
    globalThis.FormData = function(){ this._f = []; };
    FormData.prototype.append = function(k,v){ this._f.push([String(k), (v&&v._parts!==undefined)? v : String(v)]); };
    FormData.prototype.entries = function(){ return this._f.slice(); };
  }

  // ---- Response ----
  function mkHeaders(h){ try { return new Headers(h||{}); } catch(e){ return new Headers({}); } }
  globalThis.__mkResponse = function(o){
    var body = o.body || '';
    var resp = {
      ok: !!o.ok, status: o.status|0, statusText: o.statusText||'',
      url: o.url||'', headers: mkHeaders(o.headers),
      _body: body,
      text: function(){ return Promise.resolve(this._body); },
      json: function(){ var self=this; return Promise.resolve().then(function(){ return JSON.parse(self._body); }); },
      arrayBuffer: function(){ return Promise.resolve(this._body); },
      blob: function(){ return Promise.resolve(new Blob([this._body])); },
      clone: function(){ return __mkResponse(o); }
    };
    return resp;
  };

  // ---- fetch (synchronous transport, await-compatible) ----
  globalThis.fetch = function(url, options){
    options = options || {};
    var s = (typeof url === 'string') ? url : (url && url.href ? url.href : String(url));
    var hdrs = {};
    try {
      if (options.headers) {
        if (options.headers._m) hdrs = options.headers._m;
        else if (typeof options.headers.entries === 'function') { try { options.headers.forEach(function(v,k){hdrs[k]=v;}); } catch(e){ hdrs = options.headers; } }
        else hdrs = options.headers;
      }
    } catch(e){}
    var body = null;
    if (options.body != null) {
      if (typeof options.body === 'string') body = options.body;
      else if (options.body._f) {
        // FormData -> urlencoded (enough for OAuth/token endpoints)
        body = options.body._f.map(function(p){ return encodeURIComponent(p[0])+'='+encodeURIComponent(String(p[1] && p[1]._parts ? p[1]._parts.join('') : p[1])); }).join('&');
        if (!hdrs['content-type']) hdrs['content-type'] = 'application/x-www-form-urlencoded';
      } else { try { body = JSON.stringify(options.body); } catch(e){ body = String(options.body); } }
    }
    var sig = null;
    try { if (options.signal) sig = { aborted: !!options.signal.aborted }; } catch(e){}
    if (sig && sig.aborted) return Promise.reject(new Error('Aborted'));
    var req = { method: options.method||'GET', headers: hdrs, body: body };
    var raw = __hostFetchSync(s, JSON.stringify(req));
    var o = JSON.parse(raw);
    if (o.__error) return Promise.reject(new Error(o.__error));
    if (sig && sig.aborted) return Promise.reject(new Error('Aborted'));
    return Promise.resolve(__mkResponse(o));
  };

  // ---- appAttestation (explicitly unsupported on desktop) ----
  if (typeof appAttestation === 'undefined') {
    globalThis.appAttestation = {
      attest: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); },
      fetch: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); },
      request: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); }
    };
  }
})();
"#;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SongContext {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub artist: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub query: String,
}

impl SongContext {
    pub fn from_track(t: &crate::core::Track) -> Self {
        Self {
            id: t.id.clone(),
            title: t.title.clone(),
            artists: t.artists.clone(),
            artist: t.artist_line(),
            album: t.album.clone(),
            duration: t.duration_secs,
            query: t.module_query(),
        }
    }
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "title": self.title,
            "artists": self.artists,
            "artist": self.artist,
            "album": self.album,
            "albumId": null,
            "duration": self.duration,
            "durationMs": self.duration.map(|d| d as u64 * 1000),
            "explicit": null,
            "year": null,
            "query": self.query,
            "thumbnailUrl": null,
        })
    }
}

/// A single JS module + its settings. Each call gets a fresh Runtime (isolation).
pub struct JsModule {
    pub js: String,
    pub settings: HashMap<String, serde_json::Value>,
    pub timeout_secs: u64,
}

impl JsModule {
    pub fn new(js: String, settings: HashMap<String, serde_json::Value>) -> Self {
        Self {
            js,
            settings,
            timeout_secs: 15,
        }
    }

    fn context_json(&self, song: &SongContext, extra_track: Option<serde_json::Value>) -> String {
        let mut settings_obj = serde_json::Map::new();
        for (k, v) in &self.settings {
            settings_obj.insert(k.clone(), serde_json::json!({"value": v}));
        }
        let ctx = serde_json::json!({
            "settings": settings_obj,
            "song": song.to_json(),
            "track": extra_track.clone().unwrap_or(serde_json::Value::Null),
            "metadata": extra_track.clone().unwrap_or(serde_json::Value::Null),
            "item": extra_track.unwrap_or(serde_json::Value::Null),
        });
        serde_json::to_string(&ctx).unwrap_or_else(|_| "{}".into())
    }

    fn run(&self, call_js: &str) -> Result<serde_json::Value> {
        let js_src = self.js.clone();
        let call_js = call_js.to_string();
        // QuickJS is not Send — keep everything on one thread, with a hard
        // timeout so third-party JS can never freeze the TUI (spec: 15 s
        // per module call). A runaway engine thread may linger, the call
        // itself always returns.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(run_on_current_thread(&js_src, &call_js));
        });
        match rx.recv_timeout(std::time::Duration::from_secs(self.timeout_secs)) {
            Ok(r) => r,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                anyhow::bail!("module timed out after {}s", self.timeout_secs)
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                anyhow::bail!("JS thread panicked")
            }
        }
    }

    /// searchTracks(query, limit, context) -> Vec<track>
    pub fn search_tracks(
        &self,
        query: &str,
        limit: usize,
        song: &SongContext,
    ) -> Result<Vec<serde_json::Value>> {
        let ctx = self.context_json(song, None);
        let call = format!(
            "globalThis.__result = globalThis.__mod.searchTracks({}, {}, {});",
            serde_json::to_string(query).unwrap(),
            limit,
            ctx
        );
        let v = self.run(&call)?;
        // Accept an array or {tracks:[...]}
        if let Some(arr) = v.as_array() {
            return Ok(arr.clone());
        }
        if let Some(arr) = v.get("tracks").and_then(|t| t.as_array()) {
            return Ok(arr.clone());
        }
        bail!("searchTracks returned an unexpected shape: {}", v);
    }

    /// getTrackStreamUrl(trackId, quality, context) -> stream object
    pub fn stream_url(
        &self,
        track_id: &str,
        quality: &serde_json::Value,
        song: &SongContext,
        track: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let ctx = self.context_json(song, Some(track.clone()));
        let call = format!(
            "globalThis.__result = globalThis.__mod.getTrackStreamUrl({}, {}, {});",
            serde_json::to_string(track_id).unwrap(),
            serde_json::to_string(quality).unwrap(),
            ctx
        );
        self.run(&call)
    }

    pub fn lyrics(&self, song: &SongContext) -> Result<Option<serde_json::Value>> {
        let ctx = self.context_json(song, None);
        let song_json = serde_json::to_string(&song.to_json()).unwrap();
        let call = format!(
            "globalThis.__result = (globalThis.__mod.getLyrics ? globalThis.__mod.getLyrics({}, {}) : null);",
            song_json, ctx
        );
        let v = self.run(&call)?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(v))
    }

    #[allow(dead_code)]
    pub fn track_metadata(&self, song: &SongContext) -> Result<Option<serde_json::Value>> {
        let ctx = self.context_json(song, None);
        let song_json = serde_json::to_string(&song.to_json()).unwrap();
        let call = format!(
            "globalThis.__result = (globalThis.__mod.getTrackMetadata ? globalThis.__mod.getTrackMetadata({}, {}) : null);",
            song_json, ctx
        );
        let v = self.run(&call)?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(v))
    }

    /// List exports (used to verify capabilities at install time).
    pub fn exports(&self) -> Result<Vec<String>> {
        let v = self.run("globalThis.__result = Object.keys(globalThis.__mod);")?;
        let arr = v.as_array().context("no exports")?;
        Ok(arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect())
    }
}

fn run_on_current_thread(js_src: &str, call_js: &str) -> Result<serde_json::Value> {
    let rt = Runtime::new().context("cannot create QuickJS Runtime")?;
    let ctx = JsContext::full(&rt).context("cannot create QuickJS Context")?;
    ctx.with(|ctx| -> Result<serde_json::Value> {
        install_hosts(ctx.clone())?;
        ctx.eval::<(), _>(PRELUDE.as_bytes())
            .map_err(|e| anyhow::anyhow!("prelude error: {e:?}"))?;

        // CommonJS shim
        let wrapped = format!(
            "globalThis.module = {{exports:{{}}}}; globalThis.exports = globalThis.module.exports;\n{js_src}\n;globalThis.__mod = (globalThis.module && globalThis.module.exports) || {{}};"
        );
        if let Err(e) = ctx.eval::<(), _>(wrapped.into_bytes()) {
            let detail = ctx.catch();
            let msg = stringify_value(&ctx, &detail);
            bail!("provider.js error: {e:?}: {msg}");
        }
        // Sanity check: __mod exists
        let has: bool = ctx
            .eval("typeof globalThis.__mod !== 'undefined'")
            .unwrap_or(false);

        if !has {
            bail!("provider.js did not export module.exports");
        }
        // Invoke
        if let Err(e) = ctx.eval::<(), _>(call_js.as_bytes()) {
            let detail = ctx.catch();
            bail!("module call failed: {e:?}: {}", stringify_value(&ctx, &detail));
        }
        let res: Value = ctx
            .eval("__resultToJson()")
            .map_err(|e| anyhow::anyhow!("missing __result: {e:?}"))?;
        // __resultToJson returns a JSON string (or Promise -> JSON string)
        let json_str: String = rquickjs::FromJs::from_js(&ctx, res)
            .map_err(|e| anyhow::anyhow!("result conversion: {e:?}"))?;
        serde_json::from_str(&json_str).context("module result is not JSON")
    })
}

fn stringify_value<'a>(ctx: &rquickjs::Ctx<'a>, v: &Value<'a>) -> String {
    match ctx.json_stringify(v.clone()) {
        Ok(Some(s)) => s.to_string().unwrap_or_else(|_| format!("{v:?}")),
        _ => format!("{v:?}"),
    }
}

fn install_hosts(ctx: rquickjs::Ctx) -> Result<()> {
    let g = ctx.globals();

    // --- __hostLog(level, msg) ---
    let log_f = Function::new(ctx.clone(), move |level: String, msg: String| {
        tracing::debug!(target: "module", "[js:{level}] {msg}");
    })
    .map_err(|e| anyhow::anyhow!("Function new log: {e:?}"))?;
    g.set("__hostLog", log_f)
        .map_err(|e| anyhow::anyhow!("set log: {e:?}"))?;

    // --- __hostB64Encode / __hostB64Decode ---
    let enc = Function::new(
        ctx.clone(),
        move |s: String| -> Result<String, rquickjs::Error> {
            use base64::Engine;
            Ok(base64::engine::general_purpose::STANDARD.encode(s.as_bytes()))
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("__hostB64Encode", enc)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let dec = Function::new(
        ctx.clone(),
        move |s: String| -> Result<String, rquickjs::Error> {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(s.trim())
                .map_err(|_| rquickjs::Error::Exception)?;
            String::from_utf8(bytes).map_err(|_| rquickjs::Error::Exception)
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("__hostB64Decode", dec)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // --- __hostUrlParse(url, base) -> JSON ---
    let urlp = Function::new(
        ctx.clone(),
        move |url: String, base: Option<String>| -> Result<String, rquickjs::Error> {
            let parsed = parse_url(&url, base.as_deref());
            Ok(serde_json::to_string(&parsed).unwrap_or_else(|_| "{\"__error\":\"url\"}".into()))
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("__hostUrlParse", urlp)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // --- __hostFetchSync(url, reqJson) -> respJson ---
    let fetchf = Function::new(
        ctx.clone(),
        move |url: String, req_json: String| -> Result<String, rquickjs::Error> {
            match host_fetch(&url, &req_json) {
                Ok(s) => Ok(s),
                Err(e) => Ok(serde_json::json!({"__error": format!("{e}")}).to_string()),
            }
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("__hostFetchSync", fetchf)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // --- setTimeout(func, ms) — synchronous sleep + invoke ---
    let st = Function::new(
        ctx.clone(),
        move |func: Function, ms: Option<u64>| -> Result<u32, rquickjs::Error> {
            let d = Duration::from_millis(ms.unwrap_or(0).min(15_000));
            if !d.is_zero() {
                std::thread::sleep(d);
            }
            // Invoke the callback (errors are surfaced through the Promise anyway)
            let c = func.ctx().clone();
            let _ = func.call::<_, Value>(());
            let _ = c.execute_pending_job();
            Ok(1)
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("setTimeout", st)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let ct = Function::new(ctx.clone(), move || {}).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("clearTimeout", ct)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // --- Promise drain: __resultToJson() ---
    // If __result is a Promise -> Promise.finish (drains the job queue) -> JSON.
    // Otherwise JSON.stringify(__result).
    ctx.eval::<(), _>(
        r#"
        globalThis.__resultToJson = function(){
          var r = globalThis.__result;
          if (r && typeof r.then === 'function') {
            return __hostAwaitPromise(r);
          }
          if (typeof r === 'undefined') return 'null';
          return JSON.stringify(r === undefined ? null : r);
        };
        "#
        .as_bytes(),
    )
    .map_err(|e| anyhow::anyhow!("prelude2: {e:?}"))?;

    // __hostAwaitPromise — Rust-side implementation (finish on the Promise).
    let awaiter = Function::new(
        ctx.clone(),
        move |p: Value| -> Result<String, rquickjs::Error> {
            let c = p.ctx().clone();
            let prom = rquickjs::Promise::from_value(p)?;
            // finish() drains the QuickJS queue until the Promise settles.
            let v: Value = prom.finish()?;
            let s = c
                .json_stringify(v)
                .map_err(|_| rquickjs::Error::Exception)?;
            match s {
                Some(st) => st.to_string().map_err(|_| rquickjs::Error::Exception),
                None => Ok("null".to_string()),
            }
        },
    )
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    g.set("__hostAwaitPromise", awaiter)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // Result holder
    let _: () = ctx
        .eval("globalThis.__result = null;")
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(())
}

fn parse_url(url: &str, base: Option<&str>) -> serde_json::Value {
    let joined = if let Some(b) = base {
        match url::Url::parse(b).and_then(|bb| bb.join(url)) {
            Ok(u) => u,
            Err(_) => return serde_json::json!({"__error": "invalid url"}),
        }
    } else {
        match url::Url::parse(url) {
            Ok(u) => u,
            Err(_) => return serde_json::json!({"__error": "invalid url"}),
        }
    };
    serde_json::json!({
        "href": joined.as_str(),
        "protocol": format!("{}:", joined.scheme()),
        "host": joined.host_str().unwrap_or(""),
        "hostname": joined.host_str().unwrap_or(""),
        "port": joined.port().map(|p| p.to_string()).unwrap_or_default(),
        "pathname": joined.path(),
        "search": joined.query().map(|q| format!("?{q}")).unwrap_or_default(),
        "hash": joined.fragment().map(|f| format!("#{f}")).unwrap_or_default(),
        "origin": joined.origin().ascii_serialization(),
    })
}

fn host_fetch(url: &str, req_json: &str) -> Result<String> {
    let req: serde_json::Value = serde_json::from_str(req_json).unwrap_or(serde_json::json!({}));
    let method = req
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("GET")
        .to_uppercase();
    let headers_map: HashMap<String, String> = req
        .get("headers")
        .and_then(|h| h.as_object())
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let body: Option<String> = req.get("body").and_then(|b| {
        if b.is_null() {
            None
        } else if let Some(s) = b.as_str() {
            Some(s.to_string())
        } else {
            Some(b.to_string())
        }
    });

    // 8 MiB request body limit — per spec
    if body.as_ref().map(|b| b.len()).unwrap_or(0) > 8 * 1024 * 1024 {
        bail!("request body exceeds 8 MiB");
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("tuitone/0.1 (modules; +https://github.com/lciszewski27/tuitone)")
        .build()?;

    let mut rb = match method.as_str() {
        "GET" => client.get(url),
        "POST" => client.post(url),
        "PUT" => client.put(url),
        "DELETE" => client.delete(url),
        "HEAD" => client.head(url),
        "PATCH" => client.patch(url),
        other => bail!("unsupported HTTP method: {other}"),
    };
    for (k, v) in &headers_map {
        rb = rb.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        rb = rb.body(b);
    }
    let resp = rb.send().context("fetch: connection failed")?;
    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let mut hs = serde_json::Map::new();
    for (k, v) in resp.headers().iter() {
        hs.insert(
            k.to_string(),
            serde_json::Value::String(v.to_str().unwrap_or("").to_string()),
        );
    }
    let bytes = resp.bytes().context("fetch: failed to read body")?;
    if bytes.len() > 8 * 1024 * 1024 {
        bail!("response body exceeds 8 MiB");
    }
    // Body as lossy UTF-8 (provider.js does JSON.parse/text on it anyway)
    let text = String::from_utf8_lossy(&bytes).to_string();
    Ok(serde_json::json!({
        "ok": (200..300).contains(&status),
        "status": status,
        "statusText": "",
        "url": final_url,
        "headers": hs,
        "body": text,
    })
    .to_string())
}
