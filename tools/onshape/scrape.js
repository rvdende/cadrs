// In-browser Onshape scraper. Runs inside a logged-in cad.onshape.com tab, which authenticates
// every /api request with the session cookie, and POSTs each response to tools/onshape/receiver.py.
//
// Load it in the tab with:
//   eval(await (await fetch('http://127.0.0.1:8765/scrape.js')).text()); cadrsScrape.start()
// or cadrsScrape.start({only: [<document id>, …]}) for those documents only (yours or shared).
// then poll `cadrsScrape.state`. A rerun skips every file already on disk.
//
// Layout under raw/:
//   _index/documents-<offset>.json          the document list pages
//   <did>/document.json, workspaces.json, versions.json, history.json, elements.json,
//         externalreferences.json, thumbnail.png
//   <did>/<eid>/...                         per element, depending on its type (see ELEMENT_FETCHES)
//   <did>/<eid>/rollback/bodydetails-<nn>.json, parts/bodydetails-<part>.json
//                                           a Part Studio's model at a mate connector (scrapeConnectorStates)
//   <did>/versions/<vid>/<eid>/features.json  a Part Studio at a version another document pins
(() => {
  const SINK = 'http://127.0.0.1:8765';
  // The REST API version: the one Onshape calls current (`/api/versions`), looked up when a scrape
  // starts; v17 until then (as of 2026-10-09; its responses are shaped as v10's, which the raw
  // data was first scraped with).
  let API = '/api/v17';
  const PACE_MS = 300;
  const JSON_ACCEPT = 'application/json;charset=UTF-8; qs=0.09';

  const state = { phase: 'idle', docsTotal: 0, docsDone: 0, requests: 0, skipped: 0, errors: [], current: '' };

  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const sink = (route, path, init) =>
    fetch(`${SINK}/${route}${path ? '?path=' + encodeURIComponent(path) : ''}`, { targetAddressSpace: 'loopback', ...init });

  async function log(msg) {
    try { await sink('log', null, { method: 'POST', body: `${new Date().toISOString()} ${msg}` }); } catch (e) { /* sink down */ }
  }

  async function have(path) {
    return (await sink('have', path)).status === 200;
  }

  // GET an Onshape endpoint, retrying on throttling. Returns the Response, or null on failure.
  async function get(url, accept) {
    for (let attempt = 0; attempt < 5; attempt++) {
      await sleep(PACE_MS);
      state.requests++;
      let r;
      try {
        // A request can hang forever; give each a minute.
        r = await fetch(url, { credentials: 'include', headers: { Accept: accept || JSON_ACCEPT }, signal: AbortSignal.timeout(60000) });
      } catch (e) {
        await log(`NET ${url} ${e}`);
        await sleep(2000 * (attempt + 1));
        continue;
      }
      if (r.status === 429 || r.status >= 500) {
        const wait = Number(r.headers.get('Retry-After')) * 1000 || 5000 * (attempt + 1);
        await log(`HTTP ${r.status} ${url}, retry in ${wait} ms`);
        await sleep(wait);
        continue;
      }
      if (!r.ok) {
        state.errors.push(`${r.status} ${url}`);
        await log(`HTTP ${r.status} ${url}`);
        return null;
      }
      return r;
    }
    state.errors.push(`gave up ${url}`);
    return null;
  }

  // Fetch `url` and store it at `path` unless it is already on disk. Returns parsed JSON for
  // JSON files (reading the stored copy on a rerun), else true/false.
  async function save(path, url, { binary = false, accept } = {}) {
    state.current = path;
    if (await have(path)) {
      state.skipped++;
      if (binary) return true;
      const r = await sink('raw', path);
      return r.ok ? parseJson(path, await r.text()) : null;
    }
    const r = await get(url, accept);
    if (!r) return binary ? false : null;
    let body;
    try {
      body = binary ? await r.arrayBuffer() : await r.text();
    } catch (e) {
      state.errors.push(`body ${url}: ${e}`);
      await log(`BODY ${url} ${e}`);
      return binary ? false : null;
    }
    const w = await sink('save', path, { method: 'POST', body });
    if (!w.ok) throw new Error(`sink refused ${path}: ${w.status}`);
    return binary ? true : parseJson(path, body);
  }

  // Some endpoints answer 200 with an empty body; keep going rather than lose the document.
  function parseJson(path, text) {
    try {
      return JSON.parse(text);
    } catch (e) {
      log(`BADJSON ${path} (${text.length} bytes)`);
      return null;
    }
  }

  const dwe = (d, w, e) => `d/${d}/w/${w}/e/${e}`;

  // What to fetch for each element type: [file name, url builder, options].
  const ELEMENT_FETCHES = {
    PARTSTUDIO: [
      ['features.json', (d, w, e) => `${API}/partstudios/${dwe(d, w, e)}/features`],
      // The same, with each query's entities as Onshape's topology ids (`geometryIds`): what
      // bodydetails.json lists, for queries the importer can't evaluate (an imported file's
      // entities by Onshape's own tags).
      // (Only the unversioned API fills in `geometryIds`; the numbered ones, v5 to v17, leave them out.)
      ['features-geometry.json', (d, w, e) => `/api/partstudios/${dwe(d, w, e)}/features?includeGeometryIds=true`],
      ['sketches.json', (d, w, e) => `${API}/partstudios/${dwe(d, w, e)}/sketches?includeGeometry=true`],
      // With surfaces: sheet bodies (a board's silkscreen and soldermask) are parts too.
      ['bodydetails.json', (d, w, e) => `${API}/partstudios/${dwe(d, w, e)}/bodydetails?includeSurfaces=true`],
      ['parts.json', (d, w, e) => `${API}/parts/${dwe(d, w, e)}?withThumbnails=false&includePropertyDefaults=true`],
      ['massproperties.json', (d, w, e) => `${API}/partstudios/${dwe(d, w, e)}/massproperties?massAsGroup=false`],
      ['metadata-parts.json', (d, w, e) => `${API}/metadata/${dwe(d, w, e)}/p?depth=1`],
      ['configuration.json', (d, w, e) => `${API}/elements/${dwe(d, w, e)}/configuration`],
      // The parasolid and stl exports redirect off cad.onshape.com, which a page fetch cannot
      // follow, so reference geometry comes from bodydetails and massproperties instead.
    ],
    ASSEMBLY: [
      ['definition.json', (d, w, e) => `${API}/assemblies/${dwe(d, w, e)}?includeMateFeatures=true&includeMateConnectors=true&includeNonSolids=true`],
      ['features.json', (d, w, e) => `${API}/assemblies/${dwe(d, w, e)}/features`],
      ['configuration.json', (d, w, e) => `${API}/elements/${dwe(d, w, e)}/configuration`],
    ],
    FEATURESTUDIO: [
      ['featurestudio.json', (d, w, e) => `${API}/featurestudios/${dwe(d, w, e)}`],
    ],
    VARIABLESTUDIO: [
      ['variables.json', (d, w, e) => `${API}/variables/${dwe(d, w, e)}/variables`],
    ],
    BLOB: [
      ['blob.bin', (d, w, e) => `${API}/blobelements/${dwe(d, w, e)}`, { binary: true, accept: '*/*' }],
    ],
  };

  async function scrapeDocument(doc) {
    const d = doc.id;
    const w = doc.defaultWorkspace && doc.defaultWorkspace.id;
    await save(`${d}/document.json`, `${API}/documents/${d}`);
    await save(`${d}/workspaces.json`, `${API}/documents/d/${d}/workspaces`);
    await save(`${d}/versions.json`, `${API}/documents/d/${d}/versions`);
    if (!w) { await log(`no default workspace for ${d}`); return; }
    await save(`${d}/history.json`, `${API}/documents/d/${d}/w/${w}/documenthistory`);
    const refs = await save(`${d}/externalreferences.json`, `${API}/documents/d/${d}/w/${w}/externalreferences`);
    // The versions of other documents its elements reference (a Derived feature pins one): their
    // Part Studios' feature lists then, under the referenced document's folder, so its import
    // can keep those versions in its history.
    for (const list of Object.values((refs && refs.elementExternalReferences) || {})) {
      for (const r of list || []) {
        if (r.type !== 'version' || !r.documentId || !r.id) continue;
        for (const e of r.referencedElements || []) {
          await save(`${r.documentId}/versions/${r.id}/${e}/features.json`, `${API}/partstudios/d/${r.documentId}/v/${r.id}/e/${e}/features`);
        }
      }
    }
    await save(`${d}/thumbnail.png`, `${API}/thumbnails/d/${d}/w/${w}/s/300x170`, { binary: true, accept: 'image/png' });
    const elements = await save(`${d}/elements.json`, `${API}/documents/d/${d}/w/${w}/elements`);
    for (const el of elements || []) {
      const got = {};
      for (const [file, url, opts] of ELEMENT_FETCHES[el.elementType] || []) {
        got[file] = await save(`${d}/${el.id}/${file}`, url(d, w, el.id), opts);
        if (file === 'features.json') await scrapeFrameProfiles(got[file]);
      }
      if (el.elementType === 'PARTSTUDIO') await scrapeConnectorStates(d, w, el.id, got);
    }
  }

  // A mate connector on an entity the importer can't name (an imported file's, by Onshape's
  // own tag) is placed by where Onshape has that entity (`geometryIds` in features-geometry.json,
  // looked up in bodydetails.json), and one realigned to an edge is turned the way Onshape has
  // that edge. Two cases the final model's details miss:
  // - a later feature moved or changed the body, which gave its entities new ids: the model as
  //   it was at the connector, `<eid>/rollback/bodydetails-<nn>.json` (nn its place in the
  //   feature list, two digits);
  // - a Part Studio of very many bodies, whose details come cut short: the owner part's own,
  //   `<eid>/parts/bodydetails-<part id>.json` (the id with everything but letters and digits
  //   as `_`).
  async function scrapeConnectorStates(d, w, e, got) {
    const features = (got['features-geometry.json'] && got['features-geometry.json'].features) || [];
    const final = got['bodydetails.json'];
    if (!final) return;
    const known = new Set();
    const bodies = new Set();
    for (const b of final.bodies || []) {
      bodies.add(b.id);
      for (const k of ['faces', 'edges', 'vertices']) for (const x of b[k] || []) known.add(x.id);
    }
    const idsOf = (m, pid) => {
      const p = (m.parameters || []).map((q) => q.message || q).find((q) => q.parameterId === pid);
      return ((p && p.queries) || []).flatMap((q) => (q.message || q).geometryIds || []);
    };
    for (let at = 0; at < features.length; at++) {
      const m = features[at].message || features[at];
      if (m.featureType !== 'mateConnector') continue;
      // (Its axes' edges too: an axis runs the way Onshape has the edge, start to end.)
      const ids = ['originQuery', 'primaryAxisQuery', 'secondaryAxisQuery'].flatMap((pid) => idsOf(m, pid));
      if (!ids.length || ids.every((id) => known.has(id))) continue;
      const owner = idsOf(m, 'ownerPart')[0];
      if (owner && !bodies.has(owner) && at === features.length - 1) {
        // (Nothing after it: the final model, of that part alone.)
        const name = owner.replace(/[^A-Za-z0-9]/g, '_');
        await save(`${d}/${e}/parts/bodydetails-${name}.json`,
          `${API}/parts/${dwe(d, w, e)}/partid/${encodeURIComponent(owner)}/bodydetails`);
      } else {
        await save(`${d}/${e}/rollback/bodydetails-${String(at).padStart(2, '0')}.json`,
          `${API}/partstudios/${dwe(d, w, e)}/bodydetails?rollbackBarIndex=${at}`);
      }
    }
  }

  // A Frame feature's profile is a sketch of a library document at a version, in one of its
  // configurations (`profileSketch`: the namespace `d<doc>::v<version>::e<element>::m…` and the
  // configuration's parameters). That sketch, once for each profile, under the library
  // document's folder: `<doc>/versions/<version>/<element>/sketches-<configuration>.json`, the
  // configuration as its `parameter=value` pairs joined by `;` with everything but letters,
  // digits, `=`, `.`, `-`, `_` and `;` as `_` (the importer's `configuration_key`).
  const profilesDone = new Set();
  async function scrapeFrameProfiles(features) {
    for (const f of (features && features.features) || []) {
      if (f.featureType !== 'frame') continue;
      const p = (f.parameters || []).find((q) => q.parameterId === 'profileSketch');
      const m = p && /^d([0-9a-f]+)::v([0-9a-f]+)::e([0-9a-f]+)/.exec(p.namespace || '');
      if (!m) continue;
      const pairs = (p.configuration || [])
        .map((c) => {
          const v = c.value === undefined || c.value === null ? c.expression : c.value;
          return v === undefined || v === null || !c.parameterId ? null : `${c.parameterId}=${v}`;
        })
        .filter((x) => x !== null);
      const key = pairs.join(';').replace(/[^A-Za-z0-9=.\-_;]/g, '_');
      const file = `${m[1]}/versions/${m[2]}/${m[3]}/${key ? `sketches-${key}` : 'sketches'}.json`;
      if (profilesDone.has(file)) continue;
      profilesDone.add(file);
      const conf = pairs.length ? `&configuration=${encodeURIComponent(pairs.join(';'))}` : '';
      await save(file, `${API}/partstudios/d/${m[1]}/v/${m[2]}/e/${m[3]}/sketches?includeGeometry=true${conf}`);
    }
  }

  async function listDocuments() {
    const docs = [];
    for (let offset = 0; ; offset += 20) {
      const page = await save(`_index/documents-${String(offset).padStart(5, '0')}.json`,
        `${API}/documents?filter=0&limit=20&offset=${offset}&sortColumn=createdAt&sortOrder=asc`);
      if (!page) break;
      docs.push(...page.items);
      if (!page.next || page.items.length === 0) break;
    }
    return docs;
  }

  // The API version Onshape marks current; the default above if it can't say.
  async function useCurrentApi() {
    try {
      const r = await fetch('/api/versions', { credentials: 'include', headers: { Accept: JSON_ACCEPT } });
      const current = r.ok && ((await r.json()).availableVersions || []).find(v => v.current);
      if (current && /^v\d+$/.test(current.urlSafeName)) API = `/api/${current.urlSafeName}`;
    } catch (e) { /* keep the default */ }
    await log(`api ${API}`);
  }

  async function start({ only } = {}) {
    if (state.phase === 'running') return 'already running';
    state.phase = 'running';
    state.errors = [];
    (async () => {
      try {
        if ((await (await sink('ping')).text()) !== 'pong') throw new Error('receiver not answering');
        await useCurrentApi();
        await log('scrape start');
        // Documents named by id are looked up directly, so one shared with you (not in your own
        // list) can be scraped too.
        let docs = [];
        if (only) {
          for (const id of only) {
            const doc = await save(`${id}/document.json`, `${API}/documents/${id}`);
            if (doc) docs.push(doc);
          }
        } else {
          docs = await listDocuments();
        }
        state.docsTotal = docs.length;
        for (const doc of docs) {
          state.current = doc.name;
          try { await scrapeDocument(doc); } catch (e) { state.errors.push(`${doc.id} ${e}`); await log(`ERR ${doc.id} ${e}`); }
          state.docsDone++;
          if (state.phase === 'stopping') break;
        }
        await log(`scrape end: ${state.docsDone}/${state.docsTotal} docs, ${state.requests} requests, ${state.errors.length} errors`);
        state.phase = 'done';
      } catch (e) {
        state.errors.push(String(e));
        state.phase = 'failed';
      }
    })();
    return 'started';
  }

  window.cadrsScrape = { state, start, stop: () => { state.phase = 'stopping'; } };
})();
