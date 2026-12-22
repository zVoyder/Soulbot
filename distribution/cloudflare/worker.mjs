// Public, read-only release gateway. Bind a dedicated private R2 bucket as RELEASES.
const manifestPath = "/updates/latest.json";
const immutable = /^\/releases\/[A-Za-z0-9][A-Za-z0-9._-]{0,180}\.(?:exe|exe\.sig|zip|sha256|txt)$/;

function objectKey(path) {
  return path === manifestPath || immutable.test(path) ? path.slice(1) : null;
}

function parseRange(value, size) {
  if (!value) return null;
  const match = /^bytes=(\d*)-(\d*)$/.exec(value);
  if (!match || (!match[1] && !match[2]) || size <= 0) return false;
  let start, end;
  if (!match[1]) {
    const suffix = Number(match[2]);
    if (!Number.isSafeInteger(suffix) || suffix <= 0) return false;
    start = Math.max(0, size - suffix);
    end = size - 1;
  } else {
    start = Number(match[1]);
    end = match[2] ? Math.min(Number(match[2]), size - 1) : size - 1;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start >= size || end < start) return false;
  }
  return { offset: start, length: end - start + 1 };
}

function contentType(path) {
  if (path === manifestPath) return "application/json; charset=utf-8";
  if (path.endsWith(".zip")) return "application/zip";
  if (path.endsWith(".sig") || path.endsWith(".sha256") || path.endsWith(".txt")) return "text/plain; charset=utf-8";
  return "application/octet-stream";
}

export default {
  async fetch(request, env) {
    if (!["GET", "HEAD"].includes(request.method)) return new Response(null, {status: 405, headers: {Allow: "GET, HEAD"}});
    const url = new URL(request.url);
    const key = objectKey(url.pathname);
    if (!key || url.search) return new Response(null, {status: 404});
    const meta = await env.RELEASES.head(key);
    if (!meta) return new Response(null, {status: 404});
    const headers = new Headers({
      "Content-Type": contentType(url.pathname),
      "Content-Length": String(meta.size),
      "Cache-Control": url.pathname === manifestPath ? "no-store" : "public, max-age=31536000, immutable",
      "ETag": meta.httpEtag,
      "Accept-Ranges": "bytes",
      "X-Content-Type-Options": "nosniff"
    });
    if (url.pathname !== manifestPath) {
      headers.set("Content-Disposition", 'attachment; filename="' + key.split("/").at(-1) + '"');
    }
    const range = parseRange(request.headers.get("Range"), meta.size);
    if (range === false) {
      headers.set("Content-Range", "bytes */" + meta.size);
      headers.delete("Content-Length");
      return new Response(null, {status: 416, headers});
    }
    if (range) {
      headers.set("Content-Length", String(range.length));
      headers.set("Content-Range", `bytes ${range.offset}-${range.offset + range.length - 1}/${meta.size}`);
    }
    if (request.method === "HEAD") return new Response(null, {status: range ? 206 : 200, headers});
    const object = await env.RELEASES.get(key, range ? {range} : undefined);
    if (!object) return new Response(null, {status: 404});
    // Manifest may be replaced during release cutover; never serve inconsistent metadata.
    if (object.httpEtag !== meta.httpEtag) return new Response(null, {status: 503, headers: {"Retry-After": "1"}});
    return new Response(object.body, {status: range ? 206 : 200, headers});
  }
};
