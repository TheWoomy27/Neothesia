// The controls around the falling notes. The PC runs the song (`neothesia-remote`),
// this page shows where it is and sends back what was tapped.

import init, { View } from "./neothesia_web.js";

const $ = (id) => document.getElementById(id);

const canvas = $("canvas");

let view = null;
let socket = null;
let song = null;
let state = null;
let songs = [];
let songsFolder = "";
let trackColors = [];

// ---- Connection

function send(type, fields = {}) {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify({ type, ...fields }));
  }
}

function connect() {
  if (socket && socket.readyState < WebSocket.CLOSING) return;
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  socket = new WebSocket(`${scheme}://${location.host}/ws`);

  // Keep the order, as loading a song takes a moment
  let queue = Promise.resolve();
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    queue = queue.then(() => handlers[message.type]?.(message)).catch(showError);
  };
  socket.onopen = () => notice(null);
  socket.onclose = ({ target }) => {
    if (target !== socket) return;
    // Come back when somebody looks at the page again
    if (document.hidden) return;
    if (state) {
      state = { ...state, playing: false, time: position() };
      clockStart = performance.now();
      showState();
    }
    notice("Not connected to the PC. Trying again…");
    setTimeout(connect, 1000);
  };
}

// Leave while the screen is off or another app is open, so the PC can pause the song
document.onvisibilitychange = () => {
  if (document.hidden) socket?.close();
  else connect();
};

const handlers = {
  appearance({ animation_speed, first_key, last_key, colors }) {
    trackColors = colors;
    view.set_appearance(animation_speed, first_key, last_key, new Uint8Array(colors.flat()));
    resize();
  },

  songs(message) {
    songs = message.songs;
    songsFolder = message.folder;
    showSongs();
  },

  async song(message) {
    if (song?.id !== message.id) {
      const response = await fetch(`song/${message.id}`);
      // Somebody opened another song in the meantime, and its message is on the way
      if (!response.ok) return;
      const midi = new Uint8Array(await response.arrayBuffer());
      view.load_song(midi, hiddenTracks(message.parts));
      shownTime = null;
    }
    song = message;
    // Entry N is where measure N starts, and the last one is where the song ends
    song.measureCount = Math.max(1, song.measures.length - 1);
    handlers.parts(message);
    showScreen();
  },

  song_closed() {
    song = null;
    state = null;
    view.close_song();
    showScreen();
  },

  parts({ parts }) {
    song.parts = parts;
    view.set_hidden_tracks(hiddenTracks(parts));
    showParts();
  },

  state(message) {
    state = message;
    clockStart = performance.now();
    showState();
  },

  devices({ piano, output, output_ready, outputs }) {
    $("piano-status").textContent = piano ? `${piano} connected` : "Piano not connected";

    if (!outputs.some((entry) => entry.id === output)) {
      outputs = [...outputs, { id: output, name: `${output} (not connected)` }];
    } else if (!output_ready) {
      outputs = outputs.map((entry) =>
        entry.id === output ? { ...entry, name: `${entry.name} (not ready)` } : entry,
      );
    }
    $("output").replaceChildren(...outputs.map(({ id, name }) => new Option(name, id)));
    $("output").value = output;
  },

  note({ note, on }) {
    view.user_note(note, on);
  },

  held_notes({ notes }) {
    view.release_user_notes();
    for (const note of notes) view.user_note(note, true);
  },

  error({ message }) {
    notice(message, 6000);
  },
};

function hiddenTracks(parts) {
  return Uint32Array.from(parts.flatMap((part, id) => (part.visible ? [] : [id])));
}

// ---- Song position

let clockStart = 0;
let shownTime = null;

/** Where the song is now, going by the last message from the PC */
function position() {
  let time = state.time;
  if (state.playing) {
    time += ((performance.now() - clockStart) / 1000) * state.speed;
    // Notes must not run past the keyboard while the song waits for a key
    if (state.hold_at !== null) time = Math.min(time, Math.max(state.hold_at, state.time));
  }
  return Math.min(time, song.length);
}

/** Follow the PC smoothly, and jump only when the song did */
function smoothPosition(delta) {
  if (seeking !== null) return (shownTime = seeking);

  const target = position();
  const error = target - (shownTime ?? target);
  if (shownTime === null || !state.playing || Math.abs(error) > 0.2) {
    return (shownTime = target);
  }
  return (shownTime += error * Math.min(1, delta * 30));
}

function measureAt(time) {
  let id = song.measures.findLastIndex((start) => start <= time + 0.002);
  return Math.min(Math.max(id, 0), song.measureCount - 1);
}

let lastFrame = performance.now();

function frame(now) {
  requestAnimationFrame(frame);
  const delta = Math.max(0, now - lastFrame) / 1000;
  lastFrame = now;

  if (!song || !state) return;
  const time = smoothPosition(delta);
  view.frame(time, delta);
  showPosition(time);
}

function resize() {
  const scale = window.devicePixelRatio;
  canvas.width = Math.round(canvas.clientWidth * scale);
  canvas.height = Math.round(canvas.clientHeight * scale);
  const covered = $("player").querySelector(".timeline").getBoundingClientRect().bottom;
  view.resize(canvas.width, canvas.height, scale, covered);
}

// ---- Songs screen

function showScreen() {
  $("library").hidden = song !== null;
  $("player").hidden = song === null;
  closePanels();
  if (song) $("title").textContent = song.name;
  resize();
}

function showSongs() {
  const words = $("search").value.toLowerCase().split(/\s+/);
  const found = songs.filter(({ path }) => words.every((word) => path.toLowerCase().includes(word)));

  const rows = [];
  let folder = "";
  for (const entry of found) {
    if (entry.folder !== folder) {
      folder = entry.folder;
      rows.push(element("h2", { textContent: folder }));
    }
    rows.push(
      element("button", {
        textContent: entry.name,
        onclick: () => send("open", { path: entry.path }),
      }),
    );
  }

  if (!rows.length) {
    const textContent = songs.length
      ? "No songs match your search."
      : `No songs yet. Put MIDI files in ${songsFolder} on the PC and they show up here.`;
    rows.push(element("p", { textContent }));
  }
  $("songs").replaceChildren(...rows);
}

$("search").oninput = showSongs;
$("output").onchange = ({ target }) => send("output", { id: target.value });

// ---- Player controls

function showState() {
  if (!song || !state) return;
  $("play").classList.toggle("playing", state.playing);
  $("play").setAttribute("aria-label", state.playing ? "Pause" : "Play");
  $("speed").textContent = `${Math.round(state.speed * 100)}%`;
  showLoop();
}

function showPosition(time) {
  const seconds = Math.max(0, time);
  setText($("measure"), `${measureAt(time) + 1} / ${song.measureCount}`);
  setText($("clock"), `${clock(seconds)} / ${clock(song.length)}`);

  const seek = $("seek");
  seek.style.setProperty("--position", `${(100 * seconds) / song.length}%`);
  seek.setAttribute("aria-valuemax", Math.round(song.length));
  seek.setAttribute("aria-valuenow", Math.round(seconds));
  seek.setAttribute("aria-valuetext", `Measure ${measureAt(time) + 1}`);
}

function clock(seconds) {
  const whole = Math.floor(seconds);
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

$("back").onclick = () => send("close");
// Called by the Android app's back button, which leaves this page if nothing is open here
window.goBack = () => {
  if (song) send("close");
  return song !== null;
};
$("play").onclick = togglePlay;
$("measure-back").onclick = () => send("step_measure", { forward: false });
$("measure-forward").onclick = () => send("step_measure", { forward: true });
$("slower").onclick = () => changeSpeed(-1);
$("faster").onclick = () => changeSpeed(1);
$("speed").onclick = () => send("speed", { value: 1 });

function togglePlay() {
  send(state?.playing ? "pause" : "play");
}

function changeSpeed(direction) {
  if (!state) return;
  // Whole steps of 5%, so repeated taps can't drift
  const steps = Math.round(state.speed * 20) + direction;
  // The next tap may come before the PC answers this one
  state.speed = Math.max(steps, 2) / 20;
  send("speed", { value: state.speed });
}

// Position under the finger while seeking
let seeking = null;

function seekTime({ clientX }) {
  const { left, width } = $("seek").getBoundingClientRect();
  return Math.min(Math.max((clientX - left) / width, 0), 1) * song.length;
}

$("seek").onpointerdown = (event) => {
  $("seek").setPointerCapture(event.pointerId);
  seeking = seekTime(event);
};
$("seek").onpointermove = (event) => {
  if (seeking !== null) seeking = seekTime(event);
};
$("seek").onpointerup = () => {
  if (seeking === null) return;
  send("seek", { time: seeking });
  // Stay here until the PC answers, or the notes would jump back for a moment
  state = { ...state, time: seeking, hold_at: seeking };
  clockStart = performance.now();
  seeking = null;
};
$("seek").onpointercancel = () => (seeking = null);
$("seek").onkeydown = ({ key }) => {
  if (key === "ArrowLeft") send("step_measure", { forward: false });
  if (key === "ArrowRight") send("step_measure", { forward: true });
};

document.onkeydown = (event) => {
  if (!song || event.target.closest("button, input, select, [role=slider]")) return;
  if (event.key === " ") togglePlay();
  if (event.key === "ArrowLeft") send("step_measure", { forward: false });
  if (event.key === "ArrowRight") send("step_measure", { forward: true });
};

// ---- Panels

const panels = { loop: $("loop-panel"), parts: $("parts-panel") };

function closePanels() {
  for (const [button, panel] of Object.entries(panels)) {
    panel.hidden = true;
    $(button).setAttribute("aria-expanded", "false");
  }
}

for (const [button, panel] of Object.entries(panels)) {
  $(button).onclick = () => {
    const open = panel.hidden;
    closePanels();
    panel.hidden = !open;
    $(button).setAttribute("aria-expanded", String(open));
    if (open && button === "loop" && !state?.loop) suggestLoop();
  };
}

canvas.onpointerdown = closePanels;

// The measures in the panel, which are only a suggestion until the loop is on
let loopRange = { first: 0, last: 0 };

function suggestLoop() {
  const first = measureAt(shownTime ?? 0);
  loopRange = { first, last: Math.min(first + 1, song.measureCount - 1) };
  showLoop();
}

function showLoop() {
  const active = state.loop;
  if (active) loopRange = { ...active };

  $("loop-first").textContent = loopRange.first + 1;
  $("loop-last").textContent = loopRange.last + 1;
  $("loop-toggle").textContent = active ? "Stop looping" : "Loop these measures";
  $("loop-toggle").classList.toggle("active", !active);
  $("loop").classList.toggle("active", Boolean(active));
  $("loop").textContent = active ? `${active.first + 1}–${active.last + 1}` : "Loop";

  const mark = $("seek-loop");
  mark.hidden = !active;
  if (active) {
    const start = song.measures[active.first] / song.length;
    const end = Math.min(song.measures[active.last + 1] / song.length, 1);
    mark.style.left = `${start * 100}%`;
    mark.style.width = `${(end - start) * 100}%`;
  }
}

$("loop-panel").onclick = ({ target }) => {
  const { loop: edge, step } = target.closest("button")?.dataset ?? {};
  if (!edge) return;

  const limit = song.measureCount - 1;
  loopRange[edge] = Math.min(Math.max(loopRange[edge] + Number(step), 0), limit);
  if (edge === "first") loopRange.last = Math.max(loopRange.last, loopRange.first);
  else loopRange.first = Math.min(loopRange.first, loopRange.last);

  if (state.loop) send("loop", { range: loopRange });
  else showLoop();
};

$("loop-toggle").onclick = () => {
  send("loop", { range: state.loop ? null : loopRange });
  closePanels();
};

const MODES = { play: "Play", listen: "Listen", mute: "Mute" };

function showParts() {
  const rows = song.tracks.map((track) => {
    const part = song.parts[track.id];
    const change = (fields) => send("part", { track: track.id, part: { ...part, ...fields } });
    const [r, g, b] = trackColors[track.color_id % trackColors.length];

    const swatch = element("span", { className: "swatch" });
    swatch.style.background = `rgb(${r} ${g} ${b})`;
    const count = element("small", { textContent: `${track.notes} notes` });
    const title = element("p", {}, swatch, track.name, count);

    const modes = Object.entries(MODES).map(([mode, textContent]) => {
      const button = element("button", { textContent, onclick: () => change({ mode }) });
      button.setAttribute("aria-pressed", String(part.mode === mode));
      return button;
    });

    const eye = element("button", {
      className: "eye",
      innerHTML: '<svg><use href="#i-eye" /></svg>',
      onclick: () => change({ visible: !part.visible }),
    });
    eye.setAttribute("aria-label", `Show ${track.name}`);
    eye.setAttribute("aria-pressed", String(part.visible));

    return element("div", { className: "part" }, title, element("div", { className: "modes" }, ...modes, eye));
  });
  panels.parts.replaceChildren(...rows);
}

// Each device keeps its own choice, as small screens have less room for names
function setNoteNames(show) {
  localStorage.setItem("note-names", String(show));
  $("names").setAttribute("aria-pressed", String(show));
  view.set_note_labels(show);
}

$("names").onclick = () => setNoteNames(localStorage.getItem("note-names") !== "true");

// ---- Helpers

function element(tag, properties, ...children) {
  const node = Object.assign(document.createElement(tag), properties);
  node.append(...children);
  return node;
}

function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

let noticeTimer = 0;

function notice(text, hideAfter) {
  clearTimeout(noticeTimer);
  $("notice").hidden = !text;
  $("notice").textContent = text ?? "";
  if (hideAfter) noticeTimer = setTimeout(() => notice(null), hideAfter);
}

function showError(error) {
  console.error(error);
  notice(`Something went wrong: ${error.message ?? error}`);
}

// ---- Start

try {
  await init();
  const scale = window.devicePixelRatio;
  canvas.width = Math.round(canvas.clientWidth * scale);
  canvas.height = Math.round(canvas.clientHeight * scale);
  view = await View.create(canvas, canvas.width, canvas.height, scale);

  setNoteNames(localStorage.getItem("note-names") === "true");
  new ResizeObserver(resize).observe(canvas);
  requestAnimationFrame(frame);
  connect();
} catch (error) {
  showError(error);
}
