//! QuickJS runtime for `.arch` modules (spec v1, ArchiveTune style).
//!
//! - CommonJS shim (`module.exports`)
//! - Host API: fetch/Headers/URL/atob/btoa/TextEncoder/Decoder/console/setTimeout/AbortController
//! - fetch is synchronous (blocking) — `await fetch(...)` still works because awaiting
//!   a non-Promise returns the value; `async` functions are drained via `Promise::finish`.

use anyhow::{bail, Context, Result};
use md5::Digest as _;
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
    Headers.prototype.getAll = function(k){ var v = this.get(k); return v === null ? [] : [v]; };
    Headers.prototype.set = function(k,v){ this._m[String(k).toLowerCase()] = String(v); };
    Headers.prototype.append = function(k,v){ var kk=String(k).toLowerCase(); var cur=this._m[kk]; this._m[kk]= cur===undefined? String(v): cur+', '+String(v); };
    Headers.prototype.has = function(k){ return String(k).toLowerCase() in this._m; };
    Headers.prototype.delete = function(k){ delete this._m[String(k).toLowerCase()]; };
    Headers.prototype.entries = function(){ var self=this; return Object.keys(this._m).map(function(k){ return [k, self._m[k]]; }); };
    Headers.prototype.keys = function(){ return Object.keys(this._m); };
    Headers.prototype.values = function(){ var self=this; return Object.keys(this._m).map(function(k){ return self._m[k]; }); };
    Headers.prototype.forEach = function(cb){ var self=this; Object.keys(this._m).forEach(function(k){ cb(self._m[k], k); }); };
    Headers.prototype[Symbol.iterator] = function(){ return this.entries(); };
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
    URLSearchParams.prototype.getAll = function(k){ k=String(k); return this._p.filter(function(p){return p[0]===k;}).map(function(p){return p[1];}); };
    URLSearchParams.prototype.has = function(k){ return this.get(k)!==null; };
    URLSearchParams.prototype.delete = function(k){ var kk=String(k); this._p=this._p.filter(function(p){return p[0]!==kk;}); };
    URLSearchParams.prototype.entries = function(){ return this._p.slice(); };
    URLSearchParams.prototype.keys = function(){ return this._p.map(function(p){return p[0];}); };
    URLSearchParams.prototype.values = function(){ return this._p.map(function(p){return p[1];}); };
    URLSearchParams.prototype.forEach = function(cb){ this._p.forEach(function(p){ cb(p[1], p[0]); }); };
    URLSearchParams.prototype.sort = function(){ this._p.sort(function(a,b){ return a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0; }); };
    URLSearchParams.prototype[Symbol.iterator] = function(){ return this.entries(); };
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

  // ---- Archived manifest/resolution capture (ArchiveTune extension runtime) ----
  // Extension modules may call file.downloadSegments() with only the first
  // segment/init URL; ArchiveTune matches that URL against manifests observed
  // while the module was resolving. We keep the same, bounded cache so DASH and
  // HLS playback can be handed to mpv as a full inline manifest.
  globalThis.__manifests = [];
  globalThis.__resolutions = [];
  globalThis.__transfer = null;

  function __decodeBase64Text(value) {
    try {
      return new TextDecoder().decode(Uint8Array.from(atob(String(value)), function(c){ return c.charCodeAt(0); }));
    } catch (e) { return ''; }
  }
  function __manifestText(text, base, detail) {
    if (typeof text !== 'string' || !text || text.length > 1024 * 1024) return;
    if (!(/<MPD[\s>]/i.test(text) || /^\s*#EXTM3U/.test(text))) return;
    globalThis.__manifests.push({text: text, base: String(base || ''), detail: detail || {}});
    if (globalThis.__manifests.length > 16) globalThis.__manifests.shift();
  }
  globalThis.__rememberManifestBody = function(body, base) {
    if (typeof body !== 'string' || !body || body.length > 1024 * 1024) return;
    __manifestText(body, base, {});
    if (!/^\s*[\[{]/.test(body)) return;
    var parsed;
    try { parsed = JSON.parse(body); } catch (e) { return; }
    var pending = [[parsed, 0]], visited = 0;
    while (pending.length && visited++ < 2048) {
      var item = pending.pop(), value = item[0], depth = item[1];
      if (!value || typeof value !== 'object' || depth > 8) continue;
      var raw = null;
      if (typeof value.manifest === 'string' && value.manifest.length < 1400000) raw = value.manifest;
      else if (typeof value.manifestBase64 === 'string' && value.manifestBase64.length < 1400000) raw = value.manifestBase64;
      if (raw) {
        var text = __decodeBase64Text(raw);
        if (text) {
          __manifestText(text, base, value);
          try {
            var decoded = JSON.parse(text);
            if (Array.isArray(decoded.urls)) {
              var urls = [];
              for (var i = 0; i < decoded.urls.length; i++) {
                try { urls.push(new URL(String(decoded.urls[i]), base).href); } catch (e) {}
              }
              if (urls.length) {
                globalThis.__resolutions.push({urls: urls, detail: value, mimeType: decoded.mimeType || '', codecs: decoded.codecs || ''});
                if (globalThis.__resolutions.length > 16) globalThis.__resolutions.shift();
              }
            }
          } catch (e) {}
        }
      }
      for (var key in value) {
        var child = value[key];
        if (child && typeof child === 'object') pending.push([child, depth + 1]);
      }
    }
  };

  // ---- Response ----
  function mkHeaders(h){ try { return new Headers(h||{}); } catch(e){ return new Headers({}); } }
  globalThis.__mkResponse = function(o, sync){
    var body = o.body || '';
    var b64 = o.base64 || '';
    var resp = {
      ok: !!o.ok, status: o.status|0, statusText: o.statusText||'',
      url: o.url||'', headers: mkHeaders(o.headers),
      body: body, _body: body,
      text: function(){ return sync ? body : Promise.resolve(body); },
      json: function(){ if (sync) return JSON.parse(body); return Promise.resolve().then(function(){ return JSON.parse(body); }); },
      arrayBuffer: function(){
        var bin = b64 ? atob(b64) : body;
        var bytes = [];
        for (var i = 0; i < bin.length; i++) bytes.push(bin.charCodeAt(i) & 255);
        var out = (typeof Uint8Array !== 'undefined') ? Uint8Array.from(bytes) : bytes;
        return sync ? (out.buffer || out) : Promise.resolve(out.buffer || out);
      },
      blob: function(){ var b = new Blob([body]); return sync ? b : Promise.resolve(b); },
      clone: function(){ return __mkResponse(o, sync); }
    };
    __rememberManifestBody(body, o.url || '');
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
      } else if (typeof options.body.toString === 'function' && options.body instanceof URLSearchParams) {
        body = options.body.toString();
        if (!hdrs['content-type']) hdrs['content-type'] = 'application/x-www-form-urlencoded';
      } else { try { body = JSON.stringify(options.body); } catch(e){ body = String(options.body); } }
    }
    var sig = null;
    try { if (options.signal) sig = { aborted: !!options.signal.aborted }; } catch(e){}
    if (sig && sig.aborted) {
      var aborted = new Error('Aborted');
      if (globalThis.__isExtension) throw aborted;
      return Promise.reject(aborted);
    }
    var req = { method: options.method||'GET', headers: hdrs, body: body };
    var raw = __hostFetchSync(s, JSON.stringify(req));
    var o = JSON.parse(raw);
    if (o.__error) {
      var err = new Error(o.__error);
      if (globalThis.__isExtension) throw err;
      return Promise.reject(err);
    }
    if (sig && sig.aborted) {
      var aborted2 = new Error('Aborted');
      if (globalThis.__isExtension) throw aborted2;
      return Promise.reject(aborted2);
    }
    var response = __mkResponse(o, !!globalThis.__isExtension);
    return globalThis.__isExtension ? response : Promise.resolve(response);
  };

  // ---- http (ArchiveTune extension runtime: synchronous response) ----
  function __httpResponse(o) {
    __rememberManifestBody(o.body || '', o.url || '');
    return Object.freeze({
      ok: !!o.ok, status: o.status|0, statusCode: o.status|0, statusText: o.statusText||'',
      url: o.url||'', headers: mkHeaders(o.headers), body: o.body||'', text: o.body||'',
      base64: o.base64||'',
      json: function(){ return JSON.parse(o.body||''); },
      arrayBuffer: function(){ return Uint8Array.from(atob(o.base64||''), function(c){ return c.charCodeAt(0); }).buffer; }
    });
  }
  function __httpRequest(method, url, body, headers) {
    headers = headers || {};
    var target = String(url);
    if (headers && headers.params && typeof headers.params === 'object') {
      var u = new URL(target);
      Object.keys(headers.params).forEach(function(k){ u.searchParams.set(k, headers.params[k]); });
      target = u.href;
      headers = headers.headers || {};
    }
    var hdrs = {};
    if (headers && typeof headers === 'object') {
      Object.keys(headers).forEach(function(k){ if (k !== 'params') hdrs[k] = String(headers[k]); });
    }
    var payload = body;
    if (payload != null && typeof payload !== 'string') {
      payload = JSON.stringify(payload);
      if (!Object.keys(hdrs).some(function(k){ return k.toLowerCase() === 'content-type'; })) hdrs['Content-Type'] = 'application/json';
    }
    var raw = __hostFetchSync(target, JSON.stringify({method: method, headers: hdrs, body: payload == null ? null : payload}));
    var o = JSON.parse(raw);
    if (o.__error) throw new Error(o.__error);
    return __httpResponse(o);
  }
  if (typeof http === 'undefined') {
    globalThis.http = Object.freeze({
      get: function(url, headers){ return __httpRequest('GET', url, null, headers); },
      head: function(url, headers){ return __httpRequest('HEAD', url, null, headers); },
      post: function(url, body, headers){ return __httpRequest('POST', url, body, headers); },
      put: function(url, body, headers){ return __httpRequest('PUT', url, body, headers); },
      patch: function(url, body, headers){ return __httpRequest('PATCH', url, body, headers); },
      delete: function(url, headers){ return __httpRequest('DELETE', url, null, headers); },
      request: function(url, options){ options = options || {}; return __httpRequest(options.method || 'GET', url, options.body, options.headers); },
      clearCookies: function(){ return true; }
    });
  }

  // ---- appAttestation (explicitly unsupported on desktop) ----
  if (typeof appAttestation === 'undefined') {
    globalThis.appAttestation = {
      attest: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); },
      fetch: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); },
      request: function(){ throw new Error('ATTESTATION_NOT_DECLARED'); }
    };
  }

  // ---- registerExtension (ArchiveTune v2/extension style) ----
  globalThis.__registeredExt = null;
  if (typeof registerExtension === 'undefined') {
    globalThis.registerExtension = function(ext){
      globalThis.__registeredExt = ext || {};
      return true;
    };
  }

  // ---- storage (per-module persistent KV; ArchiveTune stores typed JSON) ----
  if (typeof storage === 'undefined') {
    globalThis.storage = {
      get: function(k){
        var raw = __hostStorageGet(String(k));
        if (raw === undefined || raw === null) return undefined;
        try { return JSON.parse(raw); } catch (e) { return raw; }
      },
      set: function(k, v){ __hostStorageSet(String(k), JSON.stringify(v === undefined ? null : v)); return true; },
      remove: function(k){ __hostStorageRemove(String(k)); return true; },
      clear: function(){ __hostStorageClear(); return true; },
      keys: function(){ return __hostStorageKeys(); }
    };
  }

  // ---- file.download / file.downloadSegments ----
  function __firstManifestUrl(text, base) {
    if (/<MPD[\s>]/i.test(text)) {
      var init = text.match(/initialization\s*=\s*["']([^"']+)["']/i);
      if (!init) return '';
      try { return new URL(init[1].replace(/&amp;/g, '&'), base).href; } catch (e) { return ''; }
    }
    if (!/^\s*#EXTM3U/.test(text)) return '';
    var lines = text.split(/\r?\n/);
    for (var i = 0; i < lines.length; i++) {
      var line = lines[i].trim();
      if (line && line.charAt(0) !== '#') {
        try { return new URL(line, base).href; } catch (e) { return ''; }
      }
    }
    return '';
  }
  function __transferPathMime(path) {
    var ext = String(path || '').split('.').pop().toLowerCase();
    if (ext === 'flac') return 'audio/flac';
    if (ext === 'm4a' || ext === 'mp4') return 'audio/mp4';
    if (ext === 'mp3') return 'audio/mpeg';
    if (ext === 'ogg' || ext === 'opus') return 'audio/ogg';
    if (ext === 'aac') return 'audio/aac';
    if (ext === 'wav') return 'audio/wav';
    return '';
  }
  function __captureTransfer(urls, path, opts, segmented) {
    opts = opts || {};
    var list = Array.isArray(urls) ? urls.map(String) : [];
    if (!list.length) throw new TypeError('Invalid transfer URLs');
    var target;
    try { target = new URL(list[0]).href; } catch (e) { throw new TypeError('Invalid transfer URL'); }
    var headers = opts.headers || {};
    if (headers && headers._m) headers = headers._m;
    var result;
    if (!segmented) {
      var resolution = null;
      for (var i = globalThis.__resolutions.length - 1; i >= 0; i--) {
        if (globalThis.__resolutions[i].urls.indexOf(target) >= 0) { resolution = globalThis.__resolutions[i]; break; }
      }
      result = {url: target, headers: headers, path: String(path || '')};
      result.mimeType = (resolution && resolution.mimeType) || __transferPathMime(path);
      if (resolution && resolution.codecs) result.codecs = resolution.codecs;
      if (resolution && resolution.detail) {
        if (resolution.detail.sampleRate) result.sampleRate = resolution.detail.sampleRate;
        if (resolution.detail.bitDepth) result.bitDepth = resolution.detail.bitDepth;
      }
    } else {
      var manifest = null;
      for (var j = globalThis.__manifests.length - 1; j >= 0; j--) {
        if (__firstManifestUrl(globalThis.__manifests[j].text, globalThis.__manifests[j].base) === target) {
          manifest = globalThis.__manifests[j];
          break;
        }
      }
      if (!manifest) throw new Error('Segmented playback requires the original DASH or HLS manifest');
      var dash = /<MPD[\s>]/i.test(manifest.text);
      var codecs = '';
      var match = manifest.text.match(/codecs\s*=\s*["']([^"']+)["']/i);
      if (match) codecs = match[1];
      var sample = manifest.detail && manifest.detail.sampleRate;
      if (!sample) {
        var sr = manifest.text.match(/audioSamplingRate\s*=\s*["'](\d+)["']/i);
        if (sr) sample = Number(sr[1]);
      }
      result = {
        url: manifest.base,
        inlineManifest: manifest.text,
        headers: headers,
        path: String(path || ''),
        mimeType: dash ? 'application/dash+xml' : 'application/x-mpegURL',
        codecs: codecs
      };
      if (sample) result.sampleRate = sample;
    }
    globalThis.__transfer = result;
    var stop = new Error('Transfer delegated to the host player');
    stop.code = 'TUITIONE_TRANSFER';
    throw stop;
  }
  if (typeof file === 'undefined') {
    globalThis.file = {
      download: function(url, path, opts){ return __captureTransfer([url], path, opts, false); },
      downloadSegments: function(urls, path, opts){ return __captureTransfer(urls, path, opts, true); },
      exists: function(path){ return false; },
      delete: function(){ throw new Error('Filesystem access is unavailable during stream resolution'); }
    };
  }

  // ---- utils / matching / session (ArchiveTune extension runtime) ----
  if (typeof utils === 'undefined') {
    globalThis.utils = Object.freeze({
      appVersion: function(){ return __hostAppVersion(); },
      appUserAgent: function(){ return __hostUserAgent(); },
      randomUserAgent: function(){ return __hostUserAgent(); },
      uuid: function(){ return __hostUuid(); },
      sha256: function(value){ return __hostDigest('sha256', String(value)); },
      sha1: function(value){ return __hostDigest('sha1', String(value)); },
      md5: function(value){ return __hostDigest('md5', String(value)); },
      base64Encode: function(value){ return btoa(Array.from(new TextEncoder().encode(String(value)), function(b){ return String.fromCharCode(b); }).join('')); },
      base64Decode: function(value){ return new TextDecoder().decode(Uint8Array.from(atob(String(value)), function(c){ return c.charCodeAt(0); })); },
      sleep: function(millis){ __hostSleep(Number(millis) || 0); return true; },
      getResolutionRemainingMs: function(){ return 15000; },
      isDownloadCancelled: function(){ return false; },
      parseJSON: function(value){ return JSON.parse(value); },
      stringifyJSON: function(value){ return JSON.stringify(value); }
    });
  }
  if (typeof matching === 'undefined') {
    function __norm(value){ return String(value || '').normalize('NFKD').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim(); }
    globalThis.matching = Object.freeze({
      compareStrings: function(first, second){
        var a = __norm(first), b = __norm(second);
        if (a === b) return a ? 1 : 0;
        if (!a || !b) return 0;
        var at = a.split(' '), bt = b.split(' '), other = {}, hits = 0;
        for (var i = 0; i < bt.length; i++) other[bt[i]] = true;
        for (var j = 0; j < at.length; j++) if (other[at[j]]) hits++;
        return 2 * hits / (at.length + bt.length);
      },
      compareDuration: function(a, b){ return Math.max(0, 1 - Math.abs(Number(a) - Number(b)) / Math.max(Number(a), Number(b), 1)); }
    });
  }
  if (typeof session === 'undefined') {
    globalThis.session = Object.freeze({
      signedFetch: function(){ throw new Error('Signed sessions are not supported in tuitone'); },
      status: function(){ return {authenticated: false}; },
      clear: function(){ return {success: false}; }
    });
  }
  if (typeof gobackend === 'undefined') globalThis.gobackend = Object.freeze({});
  if (typeof ffmpeg === 'undefined') globalThis.ffmpeg = Object.freeze({});
  if (typeof log === 'undefined') globalThis.log = console;

  // ---- crypto.getRandomValues ----
  if (typeof crypto === 'undefined') { globalThis.crypto = {}; }
  if (typeof crypto.getRandomValues !== 'function') {
    crypto.getRandomValues = function(arr){
      if (!arr || typeof arr.length !== 'number') return arr;
      var bytes = __hostRandomBytes(arr.length);
      for (var i = 0; i < arr.length; i++) arr[i] = bytes[i] & 0xFF;
      return arr;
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
        let artist_details: Vec<serde_json::Value> = self
            .artists
            .iter()
            .map(|a| serde_json::json!({"name": a, "id": null}))
            .collect();
        serde_json::json!({
            "id": self.id,
            "title": self.title,
            "artists": self.artists,
            "artist": self.artist,
            "artistDetails": artist_details,
            "album": self.album,
            "albumId": null,
            "albumArtist": null,
            "duration": self.duration,
            "durationMs": self.duration.map(|d| d as u64 * 1000),
            "explicit": null,
            "year": null,
            "trackNumber": null,
            "discNumber": null,
            "query": self.query,
            "thumbnailUrl": null,
        })
    }
}

/// Map ArchiveTune extension track aliases (`name`, `track_id`, `album_name`,
/// `duration_ms`) to the fields tuitone's matcher and UI already understand.
fn normalize_track_aliases(mut value: serde_json::Value) -> serde_json::Value {
    let Some(obj) = value.as_object_mut() else {
        return value;
    };
    if !obj.contains_key("id") {
        if let Some(id) = obj.get("track_id").cloned() {
            obj.insert("id".into(), id);
        }
    }
    if !obj.contains_key("title") {
        if let Some(name) = obj.get("name").cloned() {
            obj.insert("title".into(), name);
        }
    }
    if !obj.contains_key("album") {
        if let Some(album) = obj.get("album_name").cloned() {
            obj.insert("album".into(), album);
        }
    }
    if !obj.contains_key("duration") {
        let ms = obj
            .get("duration_ms")
            .or_else(|| obj.get("durationMs"))
            .and_then(|v| v.as_u64());
        if let Some(ms) = ms {
            if ms > 0 {
                obj.insert("duration".into(), serde_json::json!(ms / 1000));
            }
        }
    }
    if !obj.contains_key("artists") {
        if let Some(artist) = obj.get("artist").cloned() {
            if artist.is_array() {
                obj.insert("artists".into(), artist);
            } else if artist.is_string() {
                obj.insert("artists".into(), serde_json::json!([artist]));
            }
        }
    }
    value
}

/// A single JS module + its settings. Each call gets a fresh Runtime (isolation).
pub struct JsModule {
    pub js: String,
    pub settings: HashMap<String, serde_json::Value>,
    pub storage_path: Option<std::path::PathBuf>,
    pub timeout_secs: u64,
}

impl JsModule {
    pub fn new(js: String, settings: HashMap<String, serde_json::Value>) -> Self {
        Self {
            js,
            settings,
            storage_path: None,
            timeout_secs: 15,
        }
    }

    pub fn with_storage(
        js: String,
        settings: HashMap<String, serde_json::Value>,
        storage_path: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            js,
            settings,
            storage_path,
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
            "prepared": song.to_json(),
            "track": extra_track.clone().unwrap_or(serde_json::Value::Null),
            "metadata": extra_track.clone().unwrap_or(serde_json::Value::Null),
            "item": extra_track.unwrap_or(serde_json::Value::Null),
        });
        serde_json::to_string(&ctx).unwrap_or_else(|_| "{}".into())
    }

    fn run(&self, call_js: &str, init_settings: bool) -> Result<serde_json::Value> {
        let js_src = self.js.clone();
        let call_js = call_js.to_string();
        let settings_json = if init_settings {
            Some(serde_json::to_string(&self.settings).unwrap_or_else(|_| "{}".into()))
        } else {
            None
        };
        let storage_path = self.storage_path.clone();
        // QuickJS is not Send — keep everything on one thread, with a hard
        // timeout so third-party JS can never freeze the TUI (spec: 15 s
        // per module call). A runaway engine thread may linger, the call
        // itself always returns.
        let (tx, rx) = std::sync::mpsc::channel();
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(self.timeout_secs);
        std::thread::spawn(move || {
            let _ = tx.send(run_on_current_thread(
                &js_src,
                &call_js,
                settings_json.as_deref(),
                storage_path.as_deref(),
                deadline,
            ));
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
            "var __providerContext = {ctx};\nglobalThis.__result = globalThis.__mod.searchTracks({}, {}, globalThis.__isExtension ? {{song: __providerContext.song}} : __providerContext);",
            serde_json::to_string(query).unwrap(),
            limit,
        );
        let v = self.run(&call, true)?;
        // Accept an array or {tracks:[...]}
        let arr = if let Some(arr) = v.as_array() {
            arr.clone()
        } else if let Some(arr) = v.get("tracks").and_then(|t| t.as_array()) {
            arr.clone()
        } else {
            bail!("searchTracks returned an unexpected shape: {}", v);
        };
        Ok(arr.into_iter().map(normalize_track_aliases).collect())
    }

    /// getTrackStreamUrl(trackId, quality, context) or ArchiveTune extension
    /// download(trackId, quality, outputPath, onProgress, options) -> stream object
    pub fn stream_url(
        &self,
        track_id: &str,
        quality: &serde_json::Value,
        song: &SongContext,
        track: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let ctx = self.context_json(song, Some(track.clone()));
        let ext_options = serde_json::json!({
            "duration_ms": song.duration.map(|d| d as u64 * 1000),
            "preparedContext": track.get("prepared_context").cloned().unwrap_or(serde_json::Value::Null),
            "song": song.to_json(),
            "playbackError": serde_json::Value::Null,
        });
        let call = format!(
            "globalThis.__transfer = null;\nglobalThis.__result = (async function(){{\n  try {{\n    var __ctx = {ctx};\n    var __value;\n    if (globalThis.__isExtension) __value = await globalThis.__mod.download({track}, {quality}, '/resolved/audio', function(){{}}, {options});\n    else if (typeof globalThis.__mod.getTrackStreamUrl === 'function') __value = await globalThis.__mod.getTrackStreamUrl({track}, {quality}, __ctx);\n    else __value = await globalThis.__mod.download({track}, {quality}, __ctx);\n    if (globalThis.__transfer) return globalThis.__transfer;\n    return __value;\n  }} catch (e) {{\n    if (globalThis.__transfer) return globalThis.__transfer;\n    throw e;\n  }}\n}})();",
            track = serde_json::to_string(track_id).unwrap(),
            quality = serde_json::to_string(quality).unwrap(),
            options = serde_json::to_string(&ext_options).unwrap(),
        );
        self.run(&call, true)
    }

    pub fn lyrics(&self, song: &SongContext) -> Result<Option<serde_json::Value>> {
        let ctx = self.context_json(song, None);
        let song_json = serde_json::to_string(&song.to_json()).unwrap();
        let call = format!(
            "var __providerContext = {ctx}; var __song = {song_json}; globalThis.__result = (globalThis.__mod.getLyrics ? globalThis.__mod.getLyrics(__song, globalThis.__isExtension ? {{song: __song}} : __providerContext) : null);"
        );
        let v = self.run(&call, true)?;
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
            "var __providerContext = {ctx}; var __song = {song_json}; globalThis.__result = (globalThis.__mod.getTrackMetadata ? globalThis.__mod.getTrackMetadata(__song, globalThis.__isExtension ? {{song: __song}} : __providerContext) : null);"
        );
        let v = self.run(&call, true)?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(v))
    }

    /// List exports (used to verify capabilities at install time).
    pub fn exports(&self) -> Result<Vec<String>> {
        let v = self.run(
            "globalThis.__result = Object.keys(globalThis.__mod);",
            false,
        )?;
        let arr = v.as_array().context("no exports")?;
        Ok(arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect())
    }
}

fn run_on_current_thread(
    js_src: &str,
    call_js: &str,
    settings_json: Option<&str>,
    storage_path: Option<&std::path::Path>,
    deadline: std::time::Instant,
) -> Result<serde_json::Value> {
    let rt = Runtime::new().context("cannot create QuickJS Runtime")?;
    // Resource limits for untrusted JS (MODULES.md promises these): a
    // 32 MiB heap + 1 MiB stack, and an interrupt handler that aborts
    // evaluation at the deadline — without it the recv_timeout in run()
    // only stops *waiting* while a runaway loop spins (and allocates)
    // forever on its abandoned thread.
    rt.set_memory_limit(32 * 1024 * 1024);
    rt.set_max_stack_size(1024 * 1024);
    rt.set_interrupt_handler(Some(Box::new(move || {
        std::time::Instant::now() >= deadline
    })));
    let ctx = JsContext::full(&rt).context("cannot create QuickJS Context")?;
    ctx.with(|ctx| -> Result<serde_json::Value> {
        install_hosts(ctx.clone(), storage_path)?;
        ctx.eval::<(), _>(PRELUDE.as_bytes())
            .map_err(|e| anyhow::anyhow!("prelude error: {e:?}"))?;

        // CommonJS + registerExtension shim
        let wrapped = format!(
            "globalThis.module = {{exports:{{}}}}; globalThis.exports = globalThis.module.exports;\n{js_src}\n;globalThis.__mod = globalThis.__registeredExt || (globalThis.module && globalThis.module.exports) || {{}};globalThis.__isExtension = !!globalThis.__registeredExt;"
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
        if let Some(sjson) = settings_json {
            // ArchiveTune extension modules receive flat, typed setting values.
            // Initialize on every call (engines are not kept alive here) and
            // surface failures, including rejected init Promises.
            let init_js = format!(
                "if (typeof globalThis.__mod.initialize === 'function') {{ if (!globalThis.__initPromise) {{ globalThis.__initPromise = (async function() {{ try {{ var __r = globalThis.__mod.initialize({sjson}); if (__r && typeof __r.then === 'function') __r = await __r; if (__r === false) throw new Error('module initialize() returned false'); }} catch (e) {{ globalThis.__initError = String((e && e.message) || e); }} }})(); __hostAwaitPromise(globalThis.__initPromise); if (globalThis.__initError) throw new Error(globalThis.__initError); }} }}"
            );
            if let Err(e) = ctx.eval::<(), _>(init_js.into_bytes()) {
                let detail = ctx.catch();
                bail!("module initialize() failed: {e:?}: {}", stringify_value(&ctx, &detail));
            }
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
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).context("module result is not JSON")?;
        if let Some(msg) = parsed.get("__tuitone_error").and_then(|v| v.as_str()) {
            let code = parsed
                .get("__tuitone_code")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            bail!(
                "module call failed: {}{}",
                code.map(|c| format!("[{c}] ")).unwrap_or_default(),
                msg
            );
        }
        Ok(parsed)
    })
}

fn stringify_value<'a>(ctx: &rquickjs::Ctx<'a>, v: &Value<'a>) -> String {
    match ctx.json_stringify(v.clone()) {
        Ok(Some(s)) => s.to_string().unwrap_or_else(|_| format!("{v:?}")),
        _ => format!("{v:?}"),
    }
}

fn load_kv(path: Option<&std::path::Path>) -> HashMap<String, String> {
    let Some(p) = path else {
        return HashMap::new();
    };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_kv(path: Option<&std::path::Path>, map: &HashMap<String, String>) {
    let Some(p) = path else {
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(s) = serde_json::to_string_pretty(map) {
        // Untrusted JS controls this map: cap total storage so a module
        // cannot fill the disk (it is also rewritten on every set()).
        if s.len() <= 1024 * 1024 {
            let _ = crate::config::write_private(p, &s);
        }
    }
}

fn install_hosts(ctx: rquickjs::Ctx, storage_path: Option<&std::path::Path>) -> Result<()> {
    let g = ctx.globals();
    let kv = std::sync::Arc::new(std::sync::Mutex::new(load_kv(storage_path)));
    let sp_owned = storage_path.map(|p| p.to_path_buf());

    // --- __hostStorageGet / Set / Remove / Clear ---
    {
        let kv = kv.clone();
        let f = Function::new(ctx.clone(), move |k: String| -> Option<String> {
            kv.lock().ok()?.get(&k).cloned()
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostStorageGet", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let kv = kv.clone();
        let sp = sp_owned.clone();
        let f = Function::new(ctx.clone(), move |k: String, v: String| {
            if let Ok(mut map) = kv.lock() {
                map.insert(k, v);
                save_kv(sp.as_deref(), &map);
            }
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostStorageSet", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let kv = kv.clone();
        let sp = sp_owned.clone();
        let f = Function::new(ctx.clone(), move |k: String| {
            if let Ok(mut map) = kv.lock() {
                map.remove(&k);
                save_kv(sp.as_deref(), &map);
            }
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostStorageRemove", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let kv = kv.clone();
        let sp = sp_owned;
        let f = Function::new(ctx.clone(), move || {
            if let Ok(mut map) = kv.lock() {
                map.clear();
                save_kv(sp.as_deref(), &map);
            }
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostStorageClear", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let kv = kv.clone();
        let f = Function::new(ctx.clone(), move || -> Vec<String> {
            kv.lock()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default()
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostStorageKeys", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }

    // --- __hostDigest(algorithm, value) -> lowercase hex ---
    {
        let f = Function::new(
            ctx.clone(),
            move |algorithm: String, value: String| -> Result<String, rquickjs::Error> {
                match algorithm.as_str() {
                    "sha256" => Ok(hex::encode(sha2::Sha256::digest(value.as_bytes()))),
                    // sha1 0.11 sits on digest 0.11 while sha2/md5 remain
                    // on digest 0.10 — qualify through sha1's own re-export.
                    "sha1" => Ok(hex::encode(<sha1::Sha1 as sha1::Digest>::digest(
                        value.as_bytes(),
                    ))),
                    "md5" => Ok(hex::encode(md5::Md5::digest(value.as_bytes()))),
                    _ => Err(rquickjs::Error::Exception),
                }
            },
        )
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostDigest", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }

    // --- extension utility helpers ---
    {
        let f = Function::new(ctx.clone(), move || uuid::Uuid::new_v4().to_string())
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostUuid", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let f = Function::new(ctx.clone(), move || env!("CARGO_PKG_VERSION").to_string())
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostAppVersion", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let f = Function::new(ctx.clone(), move || {
            format!("tuitone/{}", env!("CARGO_PKG_VERSION"))
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostUserAgent", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    {
        let f = Function::new(ctx.clone(), move |millis: u64| {
            let d = Duration::from_millis(millis.min(15_000));
            if !d.is_zero() {
                std::thread::sleep(d);
            }
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostSleep", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }

    // --- __hostRandomBytes(len) -> Vec<u8> ---
    {
        let f = Function::new(ctx.clone(), move |len: usize| -> Vec<u8> {
            let n = len.min(4096);
            let mut out = Vec::with_capacity(n);
            while out.len() < n {
                out.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
            }
            out.truncate(n);
            out
        })
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        g.set("__hostRandomBytes", f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }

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
            let norm = s.trim().replace('-', "+").replace('_', "/");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&norm)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&norm))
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
            // rquickjs 0.15: Ctx::execute_pending_job is gone;
            // drain_jobs() is the public replacement.
            let _ = c.drain_jobs();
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
          try {
            var r = globalThis.__result;
            if (r && typeof r.then === 'function') {
              return __hostAwaitPromise(r);
            }
            if (typeof r === 'undefined') return 'null';
            return JSON.stringify(r === undefined ? null : r);
          } catch (e) {
            var code = '';
            try { code = String((e && e.code) || ''); } catch (_) {}
            var message = '';
            try { message = String((e && e.message) || e || 'module call failed'); } catch (_) {}
            return JSON.stringify({__tuitone_error: message, __tuitone_code: code});
          }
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
    // Stream with an 8 MiB cap instead of buffering the whole body first:
    // the URL is module-chosen, so an endless/chunked multi-GB response
    // must not OOM the process before the size check ever runs.
    const MAX_BODY: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    {
        use std::io::Read as _;
        resp.take(MAX_BODY + 1)
            .read_to_end(&mut bytes)
            .context("fetch: failed to read body")?;
    }
    if bytes.len() as u64 > MAX_BODY {
        bail!("response body exceeds 8 MiB");
    }
    // Body as lossy UTF-8 (provider.js does JSON.parse/text on it anyway)
    let text = String::from_utf8_lossy(&bytes).to_string();
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(serde_json::json!({
        "ok": (200..300).contains(&status),
        "status": status,
        "statusText": "",
        "url": final_url,
        "headers": hs,
        "body": text,
        "base64": b64,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_extension_storage_crypto_and_file_work() {
        let dir = std::env::temp_dir().join(format!("tuitone_mod_test_{}", std::process::id()));
        let sp = dir.join("test.storage.json");
        let _ = std::fs::remove_dir_all(&dir);
        let js = r#"
            let cfg = {};
            registerExtension({
                initialize(values) {
                    cfg = values || {};
                    storage.set('seen', cfg.token || 'none');
                    return true;
                },
                searchTracks(q) {
                    const b = new Uint8Array(4);
                    crypto.getRandomValues(b);
                    return [{ id: 'tidal:track:1', title: q + ':' + storage.get('seen'), artists: ['A'] }];
                },
                download(id) {
                    return file.download('https://example.com/' + id, '/resolved/audio.flac', {
                        headers: { Authorization: 'Bearer ' + storage.get('seen') }
                    });
                }
            });
        "#;
        let mut settings = HashMap::new();
        settings.insert("token".into(), serde_json::json!("secret123"));
        let m = JsModule::with_storage(js.into(), settings, Some(sp.clone()));
        let exports = m.exports().unwrap();
        assert!(exports.contains(&"searchTracks".into()));
        assert!(exports.contains(&"download".into()));

        let song = SongContext {
            id: "1".into(),
            title: "Song".into(),
            artists: vec!["A".into()],
            artist: "A".into(),
            album: None,
            duration: Some(120),
            query: "Song - A".into(),
        };
        let found = m.search_tracks("Song", 5, &song).unwrap();
        assert_eq!(found[0]["title"], "Song:secret123");
        let stream = m
            .stream_url(
                "tidal:track:1",
                &serde_json::json!("lossless"),
                &song,
                &found[0],
            )
            .unwrap();
        assert_eq!(stream["url"], "https://example.com/tidal:track:1");
        assert_eq!(stream["headers"]["Authorization"], "Bearer secret123");
        assert!(sp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn stub_http_server() -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let server_base = base.clone();
        let handle = std::thread::spawn(move || {
            for mut stream in listener.incoming().take(8).flatten() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                let (ctype, body) = if path.starts_with("/search") {
                    ("application/json", serde_json::json!({
                        "groups": [{"kind": "track", "items": [{
                            "ref": "tidal:track:1", "title": "Song", "artists": [{"name": "Artist"}],
                            "album": {"name": "Album"}, "duration_ms": 120000
                        }]}]
                    }).to_string())
                } else if path.starts_with("/stream") {
                    ("application/json", serde_json::json!({
                        "delivery": {"url": format!("{server_base}/list.m3u8"), "packaging": "hls"},
                        "delivered": {"codec": "aac", "container": "mp4"}
                    }).to_string())
                } else if path.starts_with("/list.m3u8") {
                    (
                        "application/vnd.apple.mpegurl",
                        "#EXTM3U\n#EXTINF:4,\nseg.ts\n".to_string(),
                    )
                } else {
                    ("text/plain", "not found".to_string())
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (base, handle)
    }

    #[test]
    fn extension_fetch_stream_and_hls_manifest_capture() {
        let (base, _server) = stub_http_server();
        let js = format!(
            r#"
            registerExtension({{
                initialize(values) {{ return true; }},
                async searchTracks(q) {{
                    const response = await fetch('{base}/search?q=' + encodeURIComponent(q));
                    const data = await response.json();
                    return data.groups[0].items.map(item => ({{
                        id: item.ref, title: item.title,
                        artists: item.artists.map(a => a.name),
                        album: item.album && item.album.name,
                        duration_ms: item.duration_ms
                    }}));
                }},
                async download(id) {{
                    const response = await fetch('{base}/stream');
                    const info = await response.json();
                    const manifest = await fetch(info.delivery.url);
                    const text = await manifest.text();
                    const first = text.split(/\r?\n/).find(line => line.trim() && line.charAt(0) !== '#');
                    const segment = new URL(first, manifest.url || info.delivery.url).href;
                    file.downloadSegments([segment], '/resolved/audio.m4a', {{headers: {{Authorization: 'Bearer test'}}}});
                }}
            }});
        "#
        );
        let m = JsModule::new(js, HashMap::new());
        let song = SongContext {
            id: "1".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            artist: "Artist".into(),
            album: Some("Album".into()),
            duration: Some(120),
            query: "Song - Artist".into(),
        };
        let found = m.search_tracks("Song", 5, &song).unwrap();
        assert_eq!(found[0]["title"], "Song");
        assert_eq!(found[0]["duration"], 120);
        let stream = m
            .stream_url(
                "tidal:track:1",
                &serde_json::json!("lossless"),
                &song,
                &found[0],
            )
            .unwrap();
        assert_eq!(stream["url"], format!("{base}/list.m3u8"));
        assert_eq!(stream["mimeType"], "application/x-mpegURL");
        assert_eq!(stream["headers"]["Authorization"], "Bearer test");
        assert!(stream["inlineManifest"]
            .as_str()
            .unwrap()
            .contains("#EXTM3U"));
    }

    #[test]
    fn extension_jwt_and_typed_storage_helpers_work() {
        let js = r#"
            registerExtension({
                initialize(values) { storage.set('json', {token: values.token, n: 2}); return true; },
                searchTracks() {
                    const encoded = 'eyJzdWIiOiJ1c2VyMSIsImF1ZCI6Imh0dHBzOi8vc2VtaXRvbmUub25lL3YxIiwiZXhwIjo5OTk5OTk5OTk5fQ';
                    const claims = JSON.parse(new TextDecoder().decode(Uint8Array.from(
                        atob(encoded + '='.repeat((4 - encoded.length % 4) % 4)), c => c.charCodeAt(0))));
                    const saved = storage.get('json');
                    return [{ id: '1', title: claims.sub + ':' + saved.n, artists: ['A'], isrc: claims.aud }];
                },
                download() { return file.download('https://example.com/a.flac', '/resolved/audio.flac'); }
            });
        "#;
        let mut settings = HashMap::new();
        settings.insert("token".into(), serde_json::json!("abc"));
        let m = JsModule::new(js.into(), settings);
        let song = SongContext {
            id: "1".into(),
            title: "S".into(),
            artists: vec!["A".into()],
            artist: "A".into(),
            album: None,
            duration: None,
            query: "S - A".into(),
        };
        let found = m.search_tracks("S", 5, &song).unwrap();
        assert_eq!(found[0]["title"], "user1:2");
        assert_eq!(found[0]["isrc"], "https://semitone.one/v1");
    }

    #[test]
    fn extension_download_capture_and_track_aliases() {
        let js = r#"
            registerExtension({
                initialize(values) { return true; },
                searchTracks(q) {
                    return [
                        { track_id: 'dash-1', name: q, artist: 'Artist', duration_ms: 120000, album_name: 'Album' },
                        { track_id: 'prog-1', name: q, artists: ['Artist'] }
                    ];
                },
                download(id) {
                    if (id === 'dash-1') {
                        const mpd = '<?xml version="1.0"?><MPD><Period><AdaptationSet><Representation>' +
                            '<SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s"/>' +
                            '</Representation></AdaptationSet></Period></MPD>';
                        __rememberManifestBody(JSON.stringify({manifest: btoa(mpd)}), 'https://example.com/manifest.mpd');
                        return file.downloadSegments(['https://example.com/init.mp4'], '/resolved/audio.m4a', {
                            headers: { Authorization: 'Bearer dash' }
                        });
                    }
                    // Ignored return: the first transfer request must still win.
                    file.download('https://cdn.example.com/song.flac', '/resolved/audio.flac', {
                        headers: { Authorization: 'Bearer prog' }
                    });
                    return { ignored: true };
                }
            });
        "#;
        let m = JsModule::new(js.into(), HashMap::new());
        let song = SongContext {
            id: "1".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            artist: "Artist".into(),
            album: Some("Album".into()),
            duration: Some(120),
            query: "Song - Artist".into(),
        };
        let found = m.search_tracks("Song", 5, &song).unwrap();
        assert_eq!(found[0]["id"], "dash-1");
        assert_eq!(found[0]["title"], "Song");
        assert_eq!(found[0]["duration"], 120);
        assert_eq!(found[0]["album"], "Album");
        assert_eq!(found[0]["artists"][0], "Artist");

        // downloadSegments matches the captured MPD by its init URL and hands
        // the full inline manifest to the host (not a single segment playlist).
        let dash = m
            .stream_url("dash-1", &serde_json::json!("lossless"), &song, &found[0])
            .unwrap();
        assert_eq!(dash["url"], "https://example.com/manifest.mpd");
        assert!(dash["inlineManifest"].as_str().unwrap().contains("<MPD"));
        assert_eq!(dash["headers"]["Authorization"], "Bearer dash");

        // A direct file.download is captured even when the module ignores it.
        let prog = m
            .stream_url("prog-1", &serde_json::json!("lossless"), &song, &found[1])
            .unwrap();
        assert_eq!(prog["url"], "https://cdn.example.com/song.flac");
        assert_eq!(prog["mimeType"], "audio/flac");
        assert_eq!(prog["headers"]["Authorization"], "Bearer prog");
    }
}
