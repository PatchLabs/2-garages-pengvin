// Two-Car Garages build, adapted to vicerpf 0.11.0 XML syntax.
// editRealestate is verbatim from DarthPotato's twocar.js (the realestate XML format
// did not change between 0.5.0 and 0.11.0); editCatalog is ported to the 0.11.0
// numeric key form: <kEY>0xXXXXXXXX</kEY> instead of <kEY hex="1">byteorder</kEY>.
//
//   node build011.js <catalog_sp.zmt.xml> <realestate_data.zmt.xml> <garages.json> <out folder>
'use strict';
const fs = require('fs'), path = require('path');

const GARAGE_01 = 0xb614395b, GARAGE_02 = 0x87d55cde;
const SLOT_INDOOR = 0x8d67a626;               // slotid_garage_container
const VEHICLE_0 = '0x2255FA35', VEHICLE_1 = '0x1142580E';
const CATALOG_IN_MOD = 'pack/story000/story000.rpf/data/itemdatabase/catalog_sp.rpf/catalog_sp.zmt.xml';
const REALESTATE_IN_MOD = 'pack/story000/story000.rpf/levels/americas/script_data.rpf/realestate_data.zmt.xml';

function fail(msg) { console.error('ERROR: ' + msg); process.exit(1); }
const lines = file => fs.readFileSync(file, 'utf8').split(/(?<=\n)/);
const indent = l => l.length - l.trimStart().length;
const fmt = v => (Math.round(v * 10000) / 10000).toString();
const hex = v => '0x' + (v >>> 0).toString(16).toUpperCase().padStart(8, '0');

// garages.json templates are the key bytes low-byte-first (memory order); the
// 0.11.0 XML writes the numeric value. bytes [6c 5c b4 af] -> 0xAFB45C6C.
const templateKey = t => {
  if (!/^[0-9a-fA-F]{8}$/.test(t)) fail('template not 8 hex digits: ' + t);
  const b = Buffer.from(t, 'hex');            // b[0] is the low byte
  return hex(b[0] | (b[1] << 8) | (b[2] << 16) | (b[3] << 24));
};

// ---- catalog (0.11.0 syntax) ----------------------------------------------------------------------------------

function editCatalog(L, g) {
  const want = '<kEY>' + templateKey(g.template) + '</kEY>';
  const starts = [];
  L.forEach((l, i) => {
    if (l.trim() === want && i > 0 && L[i - 1].includes('type="_0x6B6CD5A2"')) starts.push(i);
  });
  if (starts.length !== 1) fail(g.name + ': its catalog template ' + g.template + ' was found ' + starts.length + ' times');
  const i = starts[0], ind = indent(L[i - 1]);
  let end = i;
  while (end < L.length && !(L[end].trim() === '</_0x063FA3F2>' && indent(L[end]) === ind)) end++;
  let indoor = false, changed = 0;
  for (let j = i; j < end; j++) {
    const s = L[j].trim();
    if (s === '<_0xAC2F285C>' + hex(SLOT_INDOOR) + '</_0xAC2F285C>') indoor = true;
    if (indoor && s === '<kEY>' + hex(GARAGE_01) + '</kEY>') {
      L[j] = L[j].replace(hex(GARAGE_01), hex(GARAGE_02)); changed++; indoor = false;
    } else if (indoor && s === '<kEY>' + hex(GARAGE_02) + '</kEY>') fail(g.name + ': already 2-car in this catalog (was it edited before?)');
  }
  if (changed !== 1) fail(g.name + ': ' + changed + ' indoor 1-car garage items in its template, expected 1');
}

// ---- realestate (verbatim from twocar.js 1.1.5) ----------------------------------------------------------------

function editRealestate(L, g) {
  const at = [];
  L.forEach((l, i) => { if (l.trim() === '<_0x18C30179>' + g.id + '</_0x18C30179>') at.push(i); });
  if (at.length !== 1) fail(g.name + ': found ' + at.length + ' times in the real-estate data');
  let arr = at[0];
  while (!L[arr].trim().startsWith('<_0xC24408FC n="')) arr++;
  let arrEnd = arr;
  while (L[arrEnd].trim() !== '</_0xC24408FC>') arrEnd++;
  const isId = (l, id) => l.trim() === '<_0xACEC22BE>' + id + '</_0xACEC22BE>';
  if (L.slice(arr, arrEnd).some(l => isId(l, VEHICLE_1))) fail(g.name + ': already has a second spot (was it edited before?)');
  let v0 = arr;
  while (v0 < arrEnd && !isId(L[v0], VEHICLE_0)) v0++;
  if (v0 === arrEnd) fail(g.name + ': no parking spot in the real-estate data');
  let s = v0; while (!L[s].trim().startsWith('<Item type="_0xC2801431">')) s--;
  let e = v0; while (L[e].trim() !== '</Item>') e++;
  const set = (item, tag, value) => {
    const k = item.findIndex(l => l.trim().startsWith('<' + tag + '>'));
    if (k < 0) fail(g.name + ': no ' + tag + ' in the parking spot');
    const nl = item[k].endsWith('\r\n') ? '\r\n' : '\n';
    item[k] = ' '.repeat(indent(item[k])) + '<' + tag + '>' + value + '</' + tag + '>' + nl;
  };
  const posLine = L.slice(s, e + 1).find(l => l.includes('<_0x0C928991>'));
  const z = /<_0x0C928991>([^<]*)</.exec(posLine)[1].split(',')[2].trim();   // the game's floor height, as written
  const pos = c => fmt(c.x) + ', ' + fmt(c.y) + ', ' + z + ', ' + fmt(c.x);
  if (g.car1) {
    const item = L.slice(s, e + 1);
    set(item, '_0x0C928991', pos(g.car1)); set(item, '_0xE8ABC762', fmt(g.car1.heading));
    L.splice(s, item.length, ...item);
  }
  const item = L.slice(s, e + 1);
  set(item, '_0xACEC22BE', VEHICLE_1); set(item, '_0x0C928991', pos(g.car2)); set(item, '_0xE8ABC762', fmt(g.car2.heading));
  L.splice(arrEnd, 0, ...item);
  const n = parseInt(/n="(\d+)"/.exec(L[arr])[1], 10);
  L[arr] = L[arr].replace('n="' + n + '"', 'n="' + (n + 1) + '"');
}

function build(catalog, realestate, garagesFile, out) {
  const G = JSON.parse(fs.readFileSync(garagesFile, 'utf8')).garages;
  const cat = lines(catalog), rea = lines(realestate);
  for (const g of G) { editCatalog(cat, g); editRealestate(rea, g); console.log('  ' + g.name); }
  for (const [rel, L] of [[CATALOG_IN_MOD, cat], [REALESTATE_IN_MOD, rea]]) {
    const p = path.join(out, ...rel.split('/'));
    fs.mkdirSync(path.dirname(p), { recursive: true });
    fs.writeFileSync(p, L.join(''));
  }
  console.log(G.length + ' garages written to ' + out);
}

const [cmd, ...a] = process.argv.slice(2);
if (cmd === 'build' && a.length === 4) build(...a);
else fail('usage: build011.js build <catalog.xml> <realestate.xml> <garages.json> <out>');
