'use strict';
// The user's own control of the phone. Only a page that `view --control` opened has the word for it, and only until it is
// loaded again.
const Hands = (() => {
  const meta = document.querySelector('meta[name=control]');
  const word = meta.content;
  meta.remove();
  const BEAT = 250;
  let socket = null, mine = false, timer = 0, changed = () => {};

  function end(why) {
    const s = socket;
    clearInterval(timer);
    socket = null;
    mine = false;
    if (locked()) document.exitPointerLock();
    which.replaceChildren();
    waits = null;
    down = key = was = 0;
    code = '';
    switched(null);
    if (s) {
      s.onmessage = s.onclose = null;
      try { if (s.readyState === 1) s.send('back'); } catch { }
      s.close();
    }
    changed(why || '');
  }

  // more than one iPhone: the user says which, by its name
  const which = document.getElementById('which');
  function choose(names) {
    which.replaceChildren(...names.map((name, i) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = name;
      b.addEventListener('click', () => { which.replaceChildren(); if (socket) socket.send('phone ' + i); });
      return b;
    }));
    changed('Which iPhone?');
    which.firstChild.focus();
  }

  function take() {
    if (!word || socket) return;
    const s = socket = new WebSocket(`ws://${location.host}${location.pathname.replace(/[^/]*$/, '')}hands`);
    s.binaryType = 'arraybuffer';
    s.onopen = () => {
      s.send(word);
      // the server lets go of everything when it hears nothing
      timer = setInterval(() => { if (s.readyState === 1) s.send(new Uint8Array(0)); }, BEAT);
    };
    s.onmessage = e => {
      const m = JSON.parse(e.data);
      if (m.yours) { mine = true; changed(''); listen(); }
      if (m.choose) return choose(m.choose);
      // also what became of the switch, if it did not go
      if (m.note) { changed(m.note); box.disabled = false; box.checked = real === true; }
      if (m.touch !== undefined) switched(m.touch);
      if (m.over) end(m.over);
    };
    s.onclose = () => end(mine ? 'The connection was lost, so everything was let go of.' : 'This page can not take control any more. Run iphone-mcp view --control again.');
    changed('');
  }

  const canvas = document.getElementById('picture');
  const send = (size, fill) => {
    if (!mine || socket.readyState !== 1) return;
    const b = new DataView(new ArrayBuffer(size));
    fill(b);
    socket.send(b.buffer);
  };

  // Where on the picture, as fractions of it. Its border is not part of it, and the page may be zoomed.
  function at(e) {
    const r = canvas.getBoundingClientRect(), k = r.width / (canvas.offsetWidth || 1);
    const [x0, y0, w, h] = [r.left + canvas.clientLeft * k, r.top + canvas.clientTop * k, canvas.clientWidth * k, canvas.clientHeight * k];
    const f = v => Math.min(1, Math.max(0, v)) || 0;
    return [f((e.clientX - x0) / w), f((e.clientY - y0) / h)];
  }
  const put = (b, i, [x, y]) => { b.setUint16(i, Math.round(x * 65535), true); b.setUint16(i + 2, Math.round(y * 65535), true); };

  // Moves go at once when nothing went a moment ago, else the last one follows. More than this no phone takes over Bluetooth.
  const EVERY = 8;
  // the place that was told last
  let waits = null, gate = 0, down = 0, spot = [0.5, 0.5];
  function flush() {
    if (waits) { const p = waits; waits = null; send(5, b => { b.setUint8(0, 1); put(b, 1, p); }); }
  }
  function to(p) {
    waits = spot = p;
    if (gate) return;
    flush();
    gate = setTimeout(() => { gate = 0; if (waits) to(waits); }, EVERY);
  }
  function press(bits, p) {
    // the way there comes first
    if (bits & ~down) flush(); else waits = null;
    down = bits;
    spot = p;
    send(7, b => { b.setUint8(0, 2); b.setUint8(1, bits); b.setUint8(2, canvas.width > canvas.height ? 1 : 0); put(b, 3, p); });
  }
  // Wherever a drag ends that the user did not end, the finger comes up where it stood, at rest. Back at its start it would have
  // gone over everything on the way a second time, and be a tap after a short way.
  function letGo() {
    waits = null;
    lifted();
    if (first) clearTimeout(first.timer);
    first = two = null;
    fingers.clear();
    key = was = 0;
    code = '';
    down = 0;
    send(1, b => b.setUint8(0, 4));
  }

  // Cursor lock, off unless it is chosen: only the way of the mouse counts then, and the pointer stays on the phone. Raw where
  // the browser has it, else with Windows' own acceleration, else not at all.
  const wish = document.getElementById('lock');
  let mouse = [0.5, 0.5];
  const locked = () => document.pointerLockElement === canvas;
  function lockCursor() {
    if (!canvas.requestPointerLock) return changed('This browser has no cursor lock.');
    const no = () => changed('The browser did not lock the cursor. Click the picture to try again.');
    const plain = () => { try { const p = canvas.requestPointerLock(); if (p && p.catch) p.catch(no); } catch { no(); } };
    try {
      const p = canvas.requestPointerLock({ unadjustedMovement: true });
      if (p && p.catch) p.catch(plain);
    } catch { plain(); }
  }
  // every one of the samples counts: a fast mouse sends many between two events
  function way(e) {
    let x = 0, y = 0;
    try { for (const c of e.getCoalescedEvents()) { x += c.movementX || 0; y += c.movementY || 0; } } catch { }
    return x || y ? [x, y] : [e.movementX || 0, e.movementY || 0];
  }
  function where(e) {
    if (!locked()) return mouse = at(e);
    if (e.type === 'pointermove' || e.type === 'pointerrawupdate' || e.type === 'mousemove') {
      const [x, y] = way(e), f = v => Math.min(1, Math.max(0, v));
      mouse = [f(mouse[0] + x / canvas.clientWidth), f(mouse[1] + y / canvas.clientHeight)];
    }
    return mouse;
  }
  document.addEventListener('pointerlockchange', () => {
    if (!mine) return;
    if (locked()) return changed('The cursor is locked to the iPhone. Esc frees it.');
    letGo();
    changed('The cursor is free again. Click the picture to lock it.');
  });
  wish.addEventListener('change', () => { if (!wish.checked && locked()) document.exitPointerLock(); changed(wish.checked ? 'Click the picture to lock the cursor.' : ''); });

  // Left and right only. A tap on a touchpad can come with a press that names no buttons.
  const BIT = { 0: 1, 2: 2 };
  const held = (e, pressed) => (typeof e.buttons === 'number' && e.buttons ? e.buttons & 3 : 0) | (pressed ? BIT[e.button] || 0 : 0);
  let began = false, ended = -1e9;
  function onDown(e) {
    began = true;
    if (!mine) return;
    e.preventDefault();
    listen();
    try { canvas.setPointerCapture(e.pointerId); } catch { }
    if (wish.checked && !locked() && e.pointerType !== 'pen') return lockCursor();
    press(held(e, true), where(e));
  }
  function onMove(e) {
    if (!mine) return;
    const bits = held(e);
    // a second button while one is down comes as a move
    if (down && bits !== down) return press(bits, where(e));
    to(where(e));
  }
  function onUp(e) {
    ended = performance.now();
    if (!mine) return;
    // one that was taken away has no place of its own
    if (e.type !== 'pointerup' && e.type !== 'mouseup') return press(0, spot);
    press(held(e) & ~(BIT[e.button] || 0), where(e));
  }
  // Fingers on the screen of this PC. One works as on the phone: a tap, a long press, a drag. It is pressed a moment late, as a
  // second one may follow: two scroll, and must not have tapped anything before.
  const LATE = 70, STILL = 6;
  const fingers = new Map();
  let first = null, two = null;
  function middle() {
    let x = 0, y = 0;
    for (const f of fingers.values()) { x += f.clientX; y += f.clientY; }
    return { clientX: x / fingers.size, clientY: y / fingers.size };
  }
  function begin() {
    if (!first) return;
    clearTimeout(first.timer);
    const p = first.at;
    first = null;
    press(1, p);
  }
  function fingerDown(e) {
    fingers.set(e.pointerId, e);
    if (fingers.size === 1 && !two) {
      first = { x: e.clientX, y: e.clientY, at: at(e), timer: setTimeout(begin, LATE) };
      return;
    }
    if (first) clearTimeout(first.timer);
    first = null;
    // where the first one is, not the second
    if (down) press(0, spot);
    two = middle();
  }
  function fingerMove(e) {
    if (!fingers.has(e.pointerId)) return;
    fingers.set(e.pointerId, e);
    if (two) {
      if (fingers.size < 2) return;
      const m = middle(), r = canvas.getBoundingClientRect();
      // the content follows the fingers
      turn(at(m), (two.clientX - m.clientX) / r.width, (two.clientY - m.clientY) / r.height);
      two = m;
      return;
    }
    if (first && Math.hypot(e.clientX - first.x, e.clientY - first.y) > STILL) begin();
    if (down) to(at(e));
  }
  function fingerUp(e, lost) {
    if (!fingers.delete(e.pointerId)) return;
    if (two) {
      if (!fingers.size) two = null;
      return;
    }
    if (lost) { if (first) clearTimeout(first.timer); first = null; }
    // a quick tap: down and up in one go
    begin();
    if (down) press(0, lost ? spot : at(e));
  }
  const byFinger = (f, g) => e => {
    if (e.pointerType !== 'touch') return f(e);
    if (e.type === 'pointerdown') began = true;
    if (e.type === 'pointerup') ended = performance.now();
    if (!mine) return;
    e.preventDefault();
    g(e);
  };

  if (window.PointerEvent) {
    canvas.addEventListener('pointerdown', byFinger(onDown, e => { try { canvas.setPointerCapture(e.pointerId); } catch { } fingerDown(e); }));
    canvas.addEventListener('onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove', byFinger(onMove, fingerMove));
    canvas.addEventListener('pointerup', byFinger(onUp, e => fingerUp(e, false)));
    canvas.addEventListener('pointercancel', byFinger(onUp, e => fingerUp(e, true)));
    canvas.addEventListener('lostpointercapture', byFinger(e => { if (down) onUp(e); }, e => fingerUp(e, true)));
  } else {
    canvas.addEventListener('mousedown', onDown);
    // without capture the release may come anywhere
    addEventListener('mousemove', e => { if (down || e.target === canvas) onMove(e); });
    addEventListener('mouseup', e => { if (down) onUp(e); });
    const each = (f, lost) => e => {
      if (!mine) return;
      // no mouse events are made of these then
      e.preventDefault();
      for (const t of e.changedTouches) f({ pointerId: t.identifier, clientX: t.clientX, clientY: t.clientY }, lost);
    };
    canvas.addEventListener('touchstart', each(fingerDown), { passive: false });
    canvas.addEventListener('touchmove', each(fingerMove), { passive: false });
    canvas.addEventListener('touchend', each(fingerUp, false), { passive: false });
    canvas.addEventListener('touchcancel', each(fingerUp, true), { passive: false });
  }
  // Real touch: this page's fingers are the iPhone's, each in one of three slots from down to up. The mouse is one finger. These
  // stand before the listeners above, and take everything while the switch is on.
  const SLOW = 15;
  const box = document.getElementById('touch');
  let real = null, slots = [null, null, null], late = 0;
  function switched(on) {
    real = on;
    slots = [null, null, null];
    document.getElementById('real').hidden = on === null;
    box.checked = on === true;
    box.disabled = false;
    if (on && locked()) document.exitPointerLock();
  }
  box.addEventListener('change', () => {
    if (!mine) return;
    letGo();
    // until the server says how it went
    box.disabled = true;
    changed(box.checked ? 'The iPhone gets a touch screen. Its pointer goes away.' : 'The iPhone gets its pointer back.');
    send(2, b => { b.setUint8(0, 9); b.setUint8(1, box.checked ? 1 : 0); });
  });
  function touches() {
    clearTimeout(late);
    late = 0;
    const all = slots.filter(s => s);
    send(2 + 4 * all.length, b => {
      b.setUint8(0, 8);
      b.setUint8(1, slots.reduce((n, s, i) => s ? n | 1 << i : n, 0));
      all.forEach((s, i) => put(b, 2 + 4 * i, s.at));
    });
  }
  function lifted() {
    clearTimeout(late);
    late = 0;
    slots = [null, null, null];
  }
  function finger(what, id, e) {
    const i = slots.findIndex(s => s && s.id === id);
    if (what === 'down') {
      const free = slots.indexOf(null);
      // a fourth one, or one that is there already
      if (i >= 0 || free < 0) return;
      // where the others are now comes first
      if (late) touches();
      slots[free] = { id, at: at(e) };
      return touches();
    }
    if (i < 0) return;
    if (what === 'move') {
      slots[i].at = at(e);
      if (!late) late = setTimeout(touches, SLOW);
      return;
    }
    // it comes up where it was last, and one that was taken away has no place of its own
    if (what === 'up') { slots[i].at = at(e); touches(); } else if (late) touches();
    slots[i] = null;
    touches();
  }
  const before = (name, f) => canvas.addEventListener(name, e => {
    if (!mine || real !== true) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    f(e);
  }, { capture: true, passive: false });
  if (window.PointerEvent) {
    before('pointerdown', e => {
      listen();
      try { canvas.setPointerCapture(e.pointerId); } catch { }
      if (e.pointerType !== 'mouse' || e.button === 0) finger('down', e.pointerId, e);
    });
    before('pointermove', e => finger('move', e.pointerId, e));
    before('pointerrawupdate', () => { });
    // the right button may come up while the left one stays down
    before('pointerup', e => finger('up', e.pointerId, e));
    before('pointercancel', e => finger('lost', e.pointerId, e));
    before('lostpointercapture', e => finger('lost', e.pointerId, e));
  } else {
    const each = what => e => { for (const t of e.changedTouches) finger(what, t.identifier, t); };
    before('touchstart', each('down'));
    before('touchmove', each('move'));
    before('touchend', each('up'));
    before('touchcancel', each('lost'));
    before('mousedown', e => { listen(); if (e.button === 0) finger('down', 'mouse', e); });
    addEventListener('mousemove', e => { if (mine && real === true) { e.stopImmediatePropagation(); finger('move', 'mouse', e); } }, true);
    addEventListener('mouseup', e => { if (mine && real === true && e.button === 0) { e.stopImmediatePropagation(); finger('up', 'mouse', e); } }, true);
  }
  before('click', () => { });
  before('wheel', () => changed('With real touch on, the wheel does nothing. Drag with the mouse instead.'));
  // some browsers send only the click of a tap
  canvas.addEventListener('click', e => {
    const own = locked() || wish.checked || began && performance.now() - ended < 1000;
    began = false;
    if (own || !mine || e.button !== 0) return;
    press(1, at(e));
    press(0, at(e));
  });
  canvas.addEventListener('contextmenu', e => { if (mine) e.preventDefault(); });
  canvas.addEventListener('dragstart', e => e.preventDefault());
  canvas.addEventListener('wheel', e => {
    if (!mine) return;
    e.preventDefault();
    // the browser means zoom by this, which the phone has no way for yet
    if (e.ctrlKey) return;
    const r = canvas.getBoundingClientRect();
    const unit = [1, 40, r.height * 0.9][e.deltaMode] || 1;
    let [x, y] = [e.deltaX * unit, e.deltaY * unit];
    if (e.shiftKey && !x) [x, y] = [y, 0];
    turn(where(e), x / r.width, y / r.height);
  }, { passive: false });
  function turn(p, x, y) {
    if (x || y) send(13, b => { b.setUint8(0, 3); put(b, 1, p); b.setFloat32(5, x, true); b.setFloat32(9, y, true); });
  }
  addEventListener('blur', () => { if (mine) letGo(); });

  // The keyboard. A key goes by its place, as the phone repeats it and knows its shortcuts, but only where the phone's US layout
  // makes the same character of it. Everything else goes as text: other layouts, AltGr, dead keys, Caps Lock, input methods.
  const sink = document.getElementById('sink');
  const PLACE = { Enter: 40, NumpadEnter: 40, Escape: 41, Backspace: 42, Tab: 43, Space: 44, Minus: 45, Equal: 46, BracketLeft: 47, BracketRight: 48, Backslash: 49, Semicolon: 51, Quote: 52, Backquote: 53, Comma: 54, Period: 55, Slash: 56, Home: 74, PageUp: 75, Delete: 76, End: 77, PageDown: 78, ArrowRight: 79, ArrowLeft: 80, ArrowDown: 81, ArrowUp: 82, Digit0: 39 };
  for (let i = 0; i < 26; i++) PLACE['Key' + String.fromCharCode(65 + i)] = 4 + i;
  for (let i = 1; i < 10; i++) PLACE['Digit' + i] = 29 + i;
  const SIGNS = { Space: '  ', Minus: '-_', Equal: '=+', BracketLeft: '[{', BracketRight: ']}', Backslash: '\\|', Semicolon: ';:', Quote: '\'"', Backquote: '`~', Comma: ',<', Period: '.>', Slash: '/?' };
  function american(code, shift) {
    if (code.startsWith('Key')) return shift ? code[3] : code[3].toLowerCase();
    if (code.startsWith('Digit')) return shift ? ')!@#$%^&*('[code[5]] : code[5];
    return (SIGNS[code] || '')[shift ? 1 : 0];
  }
  const apple = /Mac|iPhone|iPad/.test(navigator.platform || '');
  // Some name it only as Control and Alt: then the character tells, as a shortcut keeps the one of its key
  const altGr = e => !!e.getModifierState && e.getModifierState('AltGraph') || !apple && e.ctrlKey && e.altKey && [...(e.key || '')].length === 1 && american(e.code || '', e.shiftKey) !== e.key;
  // Control on a PC does what Command does on an iPhone
  const mods = e => (e.shiftKey ? 2 : 0) | (altGr(e) ? 0 : (e.altKey ? 4 : 0) | (e.metaKey ? 8 : 0) | (e.ctrlKey ? (apple ? 1 : 8) : 0));
  let key = 0, code = '', was = 0;
  function keys(m, k) {
    if (m === was && k === key) return;
    was = m;
    key = k;
    send(3, b => { b.setUint8(0, 5); b.setUint8(1, m); b.setUint8(2, k); });
  }
  // a message holds 16 KB, and nothing may be cut inside of a character
  function text(t) {
    const all = [...t];
    for (let i = 0; i < all.length; i += 2000) {
      const u = new TextEncoder().encode(all.slice(i, i + 2000).join(''));
      send(1 + u.length, b => { b.setUint8(0, 6); new Uint8Array(b.buffer, 1).set(u); });
    }
  }
  const act = n => send(2, b => { b.setUint8(0, 7); b.setUint8(1, n); });
  // the fields and buttons of the page itself keep their keys
  const ours = e => mine && (e.target === canvas || e.target === sink || e.target === document.body);
  const composes = e => e.isComposing || e.keyCode === 229 || e.key === 'Dead' || e.key === 'Process' || e.key === 'Unidentified';
  addEventListener('keydown', e => {
    if (!ours(e) || composes(e) || /^F\d+$/.test(e.key)) return;
    const m = mods(e), one = [...(e.key || '')].length === 1;
    if (['Shift', 'Control', 'Alt', 'Meta', 'AltGraph'].includes(e.key)) {
      if (e.key !== 'AltGraph') e.preventDefault();
      return keys(m, key);
    }
    if (one && !(m & 13) && american(e.code || '', e.shiftKey) !== e.key) {
      e.preventDefault();
      keys(0, 0);
      return text(e.key);
    }
    const k = PLACE[e.code];
    if (!k) return;
    e.preventDefault();
    // the phone repeats by itself
    if (e.repeat && e.code === code) return;
    // the same one again without a release: that got lost
    if (k === key) keys(m, 0);
    code = e.code;
    keys(m, k);
  }, true);
  addEventListener('keyup', e => {
    if (!mine) return;
    // a release may name another character than the press did, but never another place
    if (e.code === code) { code = ''; keys(mods(e), 0); }
    else if (ours(e)) keys(mods(e), key);
  }, true);
  // what an input method, a dead key or a keyboard on the screen makes
  const taken = () => { const t = sink.value; sink.value = ''; if (t && mine) text(t); };
  sink.addEventListener('compositionend', () => setTimeout(taken));
  sink.addEventListener('input', e => {
    if (e.isComposing) return;
    // a keyboard on the screen has no keys to go by
    if (e.inputType === 'deleteContentBackward') { keys(0, 42); keys(0, 0); sink.value = ''; return; }
    taken();
  });
  sink.addEventListener('blur', () => { sink.value = ''; if (mine) keys(0, 0); });
  // a hardware keyboard needs the field at once; elsewhere it would bring up the one on the screen
  const quick = !window.matchMedia || matchMedia('(any-pointer: fine)').matches && matchMedia('(any-hover: hover)').matches;
  const listen = () => { try { (quick ? sink : canvas).focus({ preventScroll: true }); } catch { } };
  for (const [id, f] of [['home', () => act(0)], ['switcher', () => act(1)], ['spotlight', () => act(2)], ['escape', () => { keys(0, 41); keys(0, 0); }], ['keyboard', () => sink.focus()]]) {
    document.getElementById(id).addEventListener('click', () => { if (!mine) return; f(); if (id !== 'keyboard') listen(); });
  }
  document.getElementById('typeit').addEventListener('click', () => {
    const f = document.getElementById('paste');
    if (!mine || !f.value) return;
    text(f.value);
    f.value = '';
    listen();
  });

  document.addEventListener('visibilitychange', () => { if (document.hidden && socket) end('You left the page, so the iPhone was given back.'); });
  addEventListener('pagehide', () => { if (socket) end(); });
  return { word, take, back: () => end(), get asked() { return !!socket && !mine; }, get mine() { return mine; }, tell(f) { changed = f; } };
})();
