// Example tuitone / ArchiveTune provider (.arch v1).
// Shows: searchTracks, getTrackStreamUrl, getLyrics, settings, fetch, URL, Headers.

async function searchTracks(query, limit, context) {
  // 1) Example use of settings + songContext
  var quality = (context.settings && context.settings.quality && context.settings.quality.value) || 'lossless';
  var songTitle = (context.song && context.song.title) || query;

  // 2) Example fetch (real request; ignored if offline)
  try {
    var r = await fetch('https://example.com/', { method: 'GET', headers: { 'User-Agent': 'tuitone-demo/0.1' } });
    // Force parsing to prove the Response implementation works
    await r.text();
  } catch (e) {
    // Offline in tests — continue with synthetic data
  }

  // 3) URL parsing (polyfill check)
  var u = new URL('/search?q=' + encodeURIComponent(query), 'https://example.com');
  if (!u.hostname) throw new Error('URL polyfill broken');

  var q = String(query || songTitle).toLowerCase();
  var tracks = [
    { id: 'demo-1', title: 'Demo Song', artists: ['Demo Artist'], album: 'Demo Album', duration: 213, explicit: false },
    { id: 'demo-2', title: 'Demo Song (Live)', artists: ['Demo Artist'], album: 'Live Demo', duration: 245 },
    { id: 'demo-3', title: 'Other Track', artists: ['Someone Else'], album: 'Other', duration: 180 }
  ];
  // Simple query filter
  var out = tracks.filter(function(t) {
    if (!q) return true;
    var hay = (t.title + ' ' + t.artists.join(' ')).toLowerCase();
    var words = q.split(/\s+/).filter(Boolean);
    return words.every(function(w) { return hay.indexOf(w) !== -1; });
  });
  return out.slice(0, limit || 10);
}

async function getTrackStreamUrl(trackId, quality, context) {
  var q = (quality === null || quality === undefined) ? 'lossless' : quality;
  // In a real module: fetch the service API with context.settings.apiToken etc.
  // The demo returns an explicitly marked test URL (not for playback).
  if (trackId === 'demo-1') {
    return {
      url: 'https://example.com/audio/demo-1.flac',
      mimeType: 'audio/flac',
      codecs: 'flac',
      bitrate: 1411000,
      sampleRate: 44100,
      variant: 'demo-' + q,
      headers: { 'User-Agent': 'tuitone-demo/0.1' },
      expiresInSeconds: 300
    };
  }
  if (trackId === 'demo-2') {
    return {
      url: 'https://example.com/audio/demo-2.m3u8',
      mimeType: 'application/x-mpegURL',
      streamType: 'hls',
      variant: 'demo-hls-' + q,
      expiresInSeconds: 300
    };
  }
  throw new Error('no stream for ' + trackId);
}

async function getLyrics(song, context) {
  return {
    format: 'lrc',
    lyrics: '[00:12.00]Hello demo world\n[00:15.00]This is a test lyric',
    author: 'demo',
    sourceUrl: 'https://example.com/lyrics'
  };
}

module.exports = { searchTracks, getTrackStreamUrl, getLyrics };
