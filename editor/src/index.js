// The in-app code editor (CodeMirror 6), exposed to the Rust UI as `window.CodeEditor`.
// Build with `npm run build` in this folder; the output is public/editor/code-editor.js.
//
// One editor view shows one file at a time. Each open file keeps its own
// state (text, undo history, selection), so switching tabs loses nothing.

import { EditorState, StateEffect, StateField, RangeSet } from '@codemirror/state';
import {
  EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter,
  drawSelection, dropCursor, rectangularSelection, crosshairCursor, highlightSpecialChars,
  gutter, GutterMarker, Decoration,
} from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import {
  autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap, completeAnyWord, snippetCompletion,
} from '@codemirror/autocomplete';
import {
  bracketMatching, foldGutter, foldKeymap, indentOnInput, indentUnit,
  syntaxHighlighting, HighlightStyle, StreamLanguage,
} from '@codemirror/language';
import { lintGutter, setDiagnostics } from '@codemirror/lint';
import { json } from '@codemirror/lang-json';
import { markdown } from '@codemirror/lang-markdown';
import { xml } from '@codemirror/lang-xml';
import { rust } from '@codemirror/lang-rust';
import { csharp } from '@codemirror/legacy-modes/mode/clike';
import { toml } from '@codemirror/legacy-modes/mode/toml';
import { lua } from '@codemirror/legacy-modes/mode/lua';
import { python } from '@codemirror/legacy-modes/mode/python';
import { properties } from '@codemirror/legacy-modes/mode/properties';
import { tags as t } from '@lezer/highlight';

function language(name) {
  switch (name) {
    case 'csharp': return StreamLanguage.define(csharp);
    case 'json': return json();
    case 'markdown': return markdown();
    case 'xml': return xml();
    case 'toml': return StreamLanguage.define(toml);
    case 'lua': return StreamLanguage.define(lua);
    case 'python': return StreamLanguage.define(python);
    case 'rust': return rust();
    case 'ini': return StreamLanguage.define(properties);
    default: return [];
  }
}

/** Script languages: their suggestions come from the launcher, which knows each runtime. */
function isScript(lang) {
  return lang === 'lua' || lang === 'python';
}

/** Whether a position is on a Python import line (suggestions there are namespaces and classes). */
function inImport(state, pos) {
  const line = state.doc.lineAt(pos);
  return /^\s*(from|import)\s/.test(line.text.slice(0, pos - line.from));
}

/** Whether a position is inside a string on its line (suggestions there are class names). */
function inString(state, pos) {
  const line = state.doc.lineAt(pos);
  let quote = null;
  for (const c of line.text.slice(0, pos - line.from)) {
    if (quote) {
      if (c === quote) quote = null;
    } else if (c === '"' || c === "'") {
      quote = c;
    }
  }
  return quote !== null;
}

// --- Breakpoints (Lua files): click left of a line number; the game pauses there. ---

const breakpointEffect = StateEffect.define({
  map: (value, mapping) => ({ pos: mapping.mapPos(value.pos), on: value.on }),
});
const clearBreakpoints = StateEffect.define();

const breakpointMarker = new (class extends GutterMarker {
  toDOM() {
    const dot = document.createElement('span');
    dot.className = 'cm-breakpoint';
    return dot;
  }
})();

const breakpointState = StateField.define({
  create: () => RangeSet.empty,
  update(set, tr) {
    set = set.map(tr.changes);
    for (const e of tr.effects) {
      if (e.is(clearBreakpoints)) set = RangeSet.empty;
      if (e.is(breakpointEffect)) {
        set = e.value.on
          ? set.update({ add: [breakpointMarker.range(e.value.pos)], sort: true })
          : set.update({ filter: (from) => from !== e.value.pos });
      }
    }
    return set;
  },
});

function hasBreakpoint(state, pos) {
  let found = false;
  state.field(breakpointState).between(pos, pos, () => { found = true; });
  return found;
}

/** The lines (from 1) with a breakpoint. */
function breakpointLines(state) {
  const lines = new Set();
  const iter = state.field(breakpointState).iter();
  for (; iter.value; iter.next()) lines.add(state.doc.lineAt(iter.from).number);
  return [...lines].sort((a, b) => a - b);
}

const breakpointGutter = [
  breakpointState,
  gutter({
    class: 'cm-breakpoint-gutter',
    markers: (view) => view.state.field(breakpointState),
    initialSpacer: () => breakpointMarker,
    domEventHandlers: {
      mousedown(view, line) {
        view.dispatch({ effects: breakpointEffect.of({ pos: line.from, on: !hasBreakpoint(view.state, line.from) }) });
        return true;
      },
    },
  }),
];

// Nodes dragged in from the live editor's scene tree: the code that finds the object, or
// with Ctrl held while dropping, a variable holding it (like Godot's Ctrl+drag).
const nodeDrop = EditorView.domEventHandlers({
  drop(event, view) {
    const data = event.dataTransfer && event.dataTransfer.getData('application/x-toto-node');
    if (!data) return false;
    let node;
    try {
      node = JSON.parse(data);
    } catch {
      return false;
    }
    const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
    if (pos == null) return false;
    const text = event.ctrlKey || event.metaKey ? node.declaration : node.find;
    event.preventDefault();
    view.dispatch({ changes: { from: pos, insert: text }, selection: { anchor: pos + text.length } });
    view.focus();
    return true;
  },
});

// The line the game is paused at.
const pausedEffect = StateEffect.define();
const pausedLine = Decoration.line({ class: 'cm-paused-line' });
const pausedState = StateField.define({
  create: () => Decoration.none,
  update(set, tr) {
    set = set.map(tr.changes);
    for (const e of tr.effects) {
      if (e.is(pausedEffect)) {
        set = e.value === null ? Decoration.none : Decoration.set([pausedLine.range(tr.state.doc.line(e.value).from)]);
      }
    }
    return set;
  },
  provide: (field) => EditorView.decorations.from(field),
});

// Colors come from the app's theme (styles.css: --text, --page, --cm-*, --syn-*…), so the
// editor follows it, light or dark.
const theme = EditorView.theme({
  '&': { height: '100%', color: 'var(--text)', backgroundColor: 'var(--page)', fontSize: '13px' },
  '.cm-scroller': { fontFamily: '"Cascadia Mono", Consolas, monospace', lineHeight: '1.6' },
  '.cm-content': { caretColor: 'var(--accent-text)', padding: '10px 0' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--accent-text)', borderLeftWidth: '2px' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, ::selection':
    { backgroundColor: 'var(--cm-selection)' },
  '.cm-activeLine': { backgroundColor: 'var(--cm-active-line)' },
  '.cm-gutters': { backgroundColor: 'var(--page)', color: 'var(--text-faint)', border: 'none' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--accent-text)' },
  '.cm-foldPlaceholder': { backgroundColor: 'var(--surface-hover)', border: 'none', color: 'var(--text-muted)' },
  '.cm-matchingBracket': { backgroundColor: 'var(--cm-bracket)', outline: 'none' },
  '.cm-searchMatch': { backgroundColor: 'var(--cm-search)' },
  '.cm-searchMatch.cm-searchMatch-selected': { backgroundColor: 'var(--cm-search-strong)' },
  '.cm-selectionMatch': { backgroundColor: 'var(--cm-selection-match)' },
  '.cm-panels': { backgroundColor: 'var(--surface)', color: 'var(--text)' },
  '.cm-panels.cm-panels-bottom': { borderTop: '1px solid var(--border)' },
  '.cm-panels.cm-panels-top': { borderBottom: '1px solid var(--border)' },
  '.cm-panel input, .cm-panel button': { fontFamily: 'inherit' },
  '.cm-textfield': { backgroundColor: 'var(--control)', border: '1px solid var(--control-border)', borderRadius: '6px', color: 'var(--text)' },
  '.cm-button': { backgroundImage: 'none', backgroundColor: 'var(--control)', border: '1px solid var(--control-border)', borderRadius: '6px', color: 'var(--text)' },
  '.cm-tooltip': { backgroundColor: 'var(--surface)', color: 'var(--text)', border: '1px solid var(--border)', borderRadius: '8px', boxShadow: 'var(--shadow-pop)' },
  '.cm-tooltip-autocomplete > ul': { fontFamily: '"Cascadia Mono", Consolas, monospace', maxHeight: '18em' },
  '.cm-tooltip-autocomplete > ul > li': { padding: '2px 8px' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'var(--accent-soft)', color: 'var(--text)' },
  '.cm-completionDetail': { color: 'var(--text-muted)', fontStyle: 'normal', marginLeft: '1em' },
  '.cm-completionMatchedText': { color: 'var(--accent-text)', textDecoration: 'none', fontWeight: '700' },
  '.cm-tooltip.cm-completionInfo': { padding: '8px 10px', maxWidth: '420px' },
  '.cm-completion-docs': { whiteSpace: 'pre-wrap', fontFamily: '"Cascadia Mono", Consolas, monospace', fontSize: '12px', color: 'var(--text-muted)' },
  '.cm-completionIcon': { opacity: '0.8' },
  '.cm-diagnostic-error': { borderLeftColor: 'var(--dot-bad)' },
  '.cm-diagnostic-warning': { borderLeftColor: 'var(--dot-warn)' },
  '.cm-breakpoint-gutter .cm-gutterElement': { display: 'flex', alignItems: 'center', justifyContent: 'center', width: '14px', cursor: 'pointer' },
  '.cm-breakpoint': { display: 'inline-block', width: '9px', height: '9px', borderRadius: '50%', backgroundColor: 'var(--dot-bad)' },
  '.cm-breakpoint-gutter .cm-gutterElement:hover .cm-breakpoint': { opacity: '0.8' },
  '.cm-paused-line': { backgroundColor: 'var(--cm-paused)', boxShadow: 'inset 3px 0 0 var(--dot-warn)' },
});

const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.modifier, t.operatorKeyword, t.controlKeyword], color: 'var(--syn-keyword)' },
  { tag: [t.string, t.special(t.string), t.regexp], color: 'var(--syn-string)' },
  { tag: [t.comment, t.lineComment, t.blockComment], color: 'var(--syn-comment)', fontStyle: 'italic' },
  { tag: [t.number, t.bool, t.null, t.atom], color: 'var(--syn-number)' },
  { tag: [t.typeName, t.className, t.namespace], color: 'var(--syn-type)' },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: 'var(--syn-function)' },
  { tag: [t.propertyName, t.attributeName], color: 'var(--syn-property)' },
  { tag: [t.tagName, t.angleBracket], color: 'var(--syn-tag)' },
  { tag: [t.meta, t.annotation, t.processingInstruction], color: 'var(--syn-meta)' },
  { tag: t.heading, color: 'var(--text)', fontWeight: '700' },
  { tag: t.link, color: 'var(--accent-text)', textDecoration: 'underline' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: t.strong, fontWeight: '700' },
  { tag: t.invalid, color: 'var(--danger)' },
]);

// LSP CompletionItemKind → CodeMirror completion type (it picks the icon).
const KIND = {
  2: 'method', 3: 'function', 4: 'function', 5: 'property', 6: 'variable', 7: 'class', 8: 'interface',
  9: 'namespace', 10: 'property', 13: 'enum', 14: 'keyword', 20: 'constant', 21: 'constant', 22: 'class',
  23: 'property', 25: 'type',
};

// Shortcuts for common modding code. Type the label (e.g. "harmonypatch") and pick it;
// Tab moves between the parts to fill in.
const MOD_SNIPPETS = [
  snippetCompletion('Logger.LogInfo(${"message"});', {
    label: 'log', detail: 'write a line to the game log', type: 'text', boost: 50,
  }),
  snippetCompletion('new Harmony(Id).PatchAll();', {
    label: 'harmonysetup', detail: 'turn on your Harmony patches (put it in Awake)', type: 'text', boost: 50,
  }),
  snippetCompletion(
    '[HarmonyPatch(typeof(${HeroController}), nameof(${HeroController}.${Start}))]\n'
      + 'internal static class ${Hero}Patch\n{\n\tprivate static void Postfix(${HeroController} __instance)\n\t{\n\t\t${}\n\t}\n}',
    { label: 'harmonypatch', detail: 'run your code after one of the game\'s methods', type: 'text', boost: 50 },
  ),
  snippetCompletion('${setting} = Config.Bind("${General}", "${Name}", ${true}, "${What it does}");', {
    label: 'configbind', detail: 'a setting players can change', type: 'text', boost: 50,
  }),
];

// The same for Lua mods (the functions are the Lua runtime's: lua/README.md).
const LUA_SNIPPETS = [
  snippetCompletion('on_update(function(dt)\n\t${}\nend)', {
    label: 'onupdate', detail: 'run code every frame', type: 'text', boost: 50,
  }),
  snippetCompletion('on_scene(function(name)\n\t${}\nend)', {
    label: 'onscene', detail: 'run code when a scene loads', type: 'text', boost: 50,
  }),
  snippetCompletion('on_key("${F5}", function()\n\t${}\nend)', {
    label: 'onkey', detail: 'run code when a key is pressed', type: 'text', boost: 50,
  }),
  snippetCompletion('local ${object} = find("${path}")\nif ${object} then\n\t${}\nend', {
    label: 'findobject', detail: 'find one of the game\'s objects', type: 'text', boost: 50,
  }),
  snippetCompletion('before("${HeroController}.${Start}", function(self, args)\n\t${}\nend)', {
    label: 'beforehook', detail: 'run code before one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('after("${HeroController}.${Start}", function(self, args, result)\n\t${}\nend)', {
    label: 'afterhook', detail: 'run code after one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('local ${speed} = setting("${Speed}", ${1}, "${What it does}")', {
    label: 'settingvalue', detail: 'a setting players can change', type: 'text', boost: 50,
  }),
  snippetCompletion('start(function()\n\t${}\n\twait(${1})\nend)', {
    label: 'startroutine', detail: 'steps with waits in between', type: 'text', boost: 50,
  }),
  snippetCompletion('listen(${button}.onClick, function()\n\t${}\nend)', {
    label: 'listenclick', detail: 'run code when a button is clicked', type: 'text', boost: 50,
  }),
];

// The same for Python mods (the functions are the Python runtime's: python/README.md).
const PYTHON_SNIPPETS = [
  snippetCompletion('@on_update\ndef ${tick}(dt):\n\t${pass}', {
    label: 'onupdate', detail: 'run code every frame', type: 'text', boost: 50,
  }),
  snippetCompletion('@on_scene\ndef ${scene_loaded}(name):\n\t${pass}', {
    label: 'onscene', detail: 'run code when a scene loads', type: 'text', boost: 50,
  }),
  snippetCompletion('@on_key("${F5}")\ndef ${pressed}():\n\t${pass}', {
    label: 'onkey', detail: 'run code when a key is pressed', type: 'text', boost: 50,
  }),
  snippetCompletion('${obj} = find("${path}")\nif ${obj}:\n\t${pass}', {
    label: 'findobject', detail: 'find one of the game\'s objects', type: 'text', boost: 50,
  }),
  snippetCompletion('@before("${HeroController}.${Start}")\ndef ${hook}(self, args):\n\t${pass}', {
    label: 'beforehook', detail: 'run code before one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('@after("${HeroController}.${Start}")\ndef ${hook}(self, args, result):\n\t${pass}', {
    label: 'afterhook', detail: 'run code after one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('${speed} = setting("${Speed}", ${1}, "${What it does}")', {
    label: 'settingvalue', detail: 'a setting players can change', type: 'text', boost: 50,
  }),
  snippetCompletion('@start\ndef ${steps}():\n\t${pass}\n\tyield wait(${1})', {
    label: 'startroutine', detail: 'steps with waits in between', type: 'text', boost: 50,
  }),
  snippetCompletion('@listen(${button}.onClick)\ndef ${clicked}():\n\t${pass}', {
    label: 'listenclick', detail: 'run code when a button is clicked', type: 'text', boost: 50,
  }),
];

// The same for Rust mods (the functions are the toto crate's: rust/README.md).
const RUST_SNIPPETS = [
  snippetCompletion('on_update(|dt| {\n\t${}\n});', {
    label: 'onupdate', detail: 'run code every frame', type: 'text', boost: 50,
  }),
  snippetCompletion('on_scene(|name| {\n\t${}\n});', {
    label: 'onscene', detail: 'run code when a scene loads', type: 'text', boost: 50,
  }),
  snippetCompletion('on_key("${F5}", || {\n\t${}\n});', {
    label: 'onkey', detail: 'run code when a key is pressed', type: 'text', boost: 50,
  }),
  snippetCompletion('if let Some(${object}) = find("${path}") {\n\t${}\n}', {
    label: 'findobject', detail: 'find one of the game\'s objects', type: 'text', boost: 50,
  }),
  snippetCompletion('before("${HeroController}.${Start}", |hook| {\n\t${}\n});', {
    label: 'beforehook', detail: 'run code before one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('after("${HeroController}.${Start}", |hook| {\n\t${}\n});', {
    label: 'afterhook', detail: 'run code after one of the game\'s methods', type: 'text', boost: 50,
  }),
  snippetCompletion('let ${speed} = setting("${Speed}", ${1.0}, "${What it does}");', {
    label: 'settingvalue', detail: 'a setting players can change', type: 'text', boost: 50,
  }),
  snippetCompletion('start(async {\n\t${}\n\twait(${1.0}).await;\n});', {
    label: 'startroutine', detail: 'steps with waits in between', type: 'text', boost: 50,
  }),
  snippetCompletion('listen(&${button}.component("Button").unwrap().get("onClick"), |_| {\n\t${}\n});', {
    label: 'listenclick', detail: 'run code when a button is clicked', type: 'text', boost: 50,
  }),
];

const SNIPPETS = { csharp: MOD_SNIPPETS, lua: LUA_SNIPPETS, python: PYTHON_SNIPPETS, rust: RUST_SNIPPETS };

class Workspace {
  /**
   * @param {HTMLElement} parent where the editor goes
   * @param {(key: string) => void} onChange called when an open file's text changes
   * @param {(key: string) => void} onSave called on Ctrl+S
   * @param {null | ((key: string, text: string, line: number, ch: number, invoked: boolean) => Promise<Array | null>)} complete
   *   code suggestions at a position (0-based line, UTF-16 column); null while unavailable
   * @param {null | ((key: string, item: string) => Promise<string | null>)} details a suggestion's signature and docs
   * @param {null | ((key: string, lines: number[]) => void)} onBreakpoints a Lua file's breakpoints changed
   */
  constructor(parent, onChange, onSave, complete, details, onBreakpoints) {
    this.states = new Map();
    this.languages = new Map();
    this.breakpoints = new Map();
    this.current = null;
    this.onChange = onChange;
    this.onSave = onSave;
    this.complete = complete;
    this.details = details;
    this.onBreakpoints = onBreakpoints;
    this.view = new EditorView({ parent, state: this.blank() });
  }

  lang() {
    return this.current === null ? null : this.languages.get(this.current);
  }

  isCSharp() {
    return this.lang() === 'csharp';
  }

  /**
   * Suggestions from the language server (C#: csharp-ls; Rust: rust-analyzer, and the
   * game's names in strings), or words from the file while it isn't ready; for Lua and
   * Python, the runtime's functions and the file's own words.
   */
  async codeSuggestions(context) {
    const lang = this.lang();
    if ((lang !== 'csharp' && lang !== 'rust' && !isScript(lang)) || !this.complete) return null;
    const key = this.current;
    const word = context.matchBefore(/[A-Za-z_][A-Za-z0-9_]*/);
    const from = word ? word.from : context.pos;
    const before = context.state.sliceDoc(from - 1, from);
    // Lua calls methods with ":" (object:SetActive); Rust names paths with "::".
    const afterDot = before === '.' || (lang === 'lua' && before === ':')
      || (lang === 'rust' && context.state.sliceDoc(from - 2, from) === '::');
    if (!context.explicit && !word && !afterDot) return null;
    // Ask at the start of the word, so one answer serves the whole word as it's typed.
    const line = context.state.doc.lineAt(from);
    let items = null;
    try {
      items = await this.complete(key, context.state.doc.toString(), line.number - 1, from - line.from, !afterDot);
    } catch {
      items = null;
    }
    if (context.aborted) return null;
    // Lua, Python: nothing known here (an object of unknown class…), so the file's words help.
    if (isScript(lang) && (!items || items.length === 0)) return completeAnyWord(context);
    if (!items) return afterDot ? null : completeAnyWord(context);
    const options = items.map((item) => ({
      label: item.label,
      type: KIND[item.kind] ?? 'text',
      apply: item.insert !== item.label ? item.insert : undefined,
      info: item.key && this.details ? () => this.describe(key, item.key) : undefined,
    }));
    // The runtime's functions and the language's words, plus the file's own words (its variables).
    if (isScript(lang) && !afterDot && !inString(context.state, from)
      && !(lang === 'python' && inImport(context.state, from))) {
      const known = new Set(options.map((o) => o.label));
      const words = completeAnyWord(context);
      for (const option of words?.options ?? []) {
        if (!known.has(option.label)) options.push(option);
      }
    }
    return { from, validFor: /^[A-Za-z0-9_]*$/, options };
  }

  /** The modding snippets, where a new word starts in C#, Lua, Python or Rust. */
  snippets(context) {
    const lang = this.lang();
    if (!SNIPPETS[lang]) return null;
    const word = context.matchBefore(/\w+/);
    if (!word && !context.explicit) return null;
    const from = word ? word.from : context.pos;
    if (context.state.sliceDoc(from - 1, from) === '.') return null;
    if (lang === 'python' && inImport(context.state, from)) return null;
    return { from, options: SNIPPETS[lang], validFor: /^\w*$/ };
  }

  async describe(key, item) {
    const text = await this.details(key, item).catch(() => null);
    if (!text) return null;
    const dom = document.createElement('div');
    dom.className = 'cm-completion-docs';
    dom.textContent = text;
    return dom;
  }

  extensions(lang, key) {
    return [
      lineNumbers(), highlightActiveLineGutter(), highlightSpecialChars(), history(), foldGutter(),
      drawSelection(), dropCursor(), nodeDrop, EditorState.allowMultipleSelections.of(true), indentOnInput(),
      syntaxHighlighting(highlight), bracketMatching(), closeBrackets(),
      autocompletion({
        override: [(c) => this.codeSuggestions(c), (c) => this.snippets(c)],
        maxRenderedOptions: 120,
        icons: true,
      }),
      rectangularSelection(), crosshairCursor(), highlightActiveLine(), highlightSelectionMatches(),
      lintGutter(), indentUnit.of('    '), EditorState.tabSize.of(4),
      keymap.of([
        { key: 'Mod-s', preventDefault: true, run: () => { if (this.current) this.onSave(this.current); return true; } },
        indentWithTab, ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap,
        ...historyKeymap, ...foldKeymap, ...completionKeymap,
      ]),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && key) this.onChange(key);
        if (lang === 'lua' && key) this.reportBreakpoints(key, update.state);
      }),
      theme, language(lang),
      ...(lang === 'lua' ? [breakpointGutter, pausedState] : []),
    ];
  }

  /** Tells the app when a file's breakpoint lines change (also when lines move). */
  reportBreakpoints(key, state) {
    const lines = breakpointLines(state);
    const text = lines.join(',');
    if (this.breakpoints.get(key) === text) return;
    this.breakpoints.set(key, text);
    if (this.onBreakpoints) this.onBreakpoints(key, lines);
  }

  /** Applies effects to a file's state, whether it's on screen or not. */
  dispatchTo(key, effects) {
    if (key === this.current) {
      this.view.dispatch({ effects });
      return;
    }
    const state = this.states.get(key);
    if (state) {
      const next = state.update({ effects }).state;
      this.states.set(key, next);
      if (this.languages.get(key) === 'lua') this.reportBreakpoints(key, next);
    }
  }

  /** Sets a Lua file's breakpoints to these lines (from 1). */
  setBreakpoints(key, lines) {
    const state = key === this.current ? this.view.state : this.states.get(key);
    if (!state || this.languages.get(key) !== 'lua') return;
    const effects = [clearBreakpoints.of(null)];
    for (const n of lines) {
      if (n >= 1 && n <= state.doc.lines) effects.push(breakpointEffect.of({ pos: state.doc.line(n).from, on: true }));
    }
    this.dispatchTo(key, effects);
  }

  /** Marks the line the game is paused at in a file (null: no longer paused there). */
  showPaused(key, line) {
    const state = key === this.current ? this.view.state : this.states.get(key);
    if (!state || this.languages.get(key) !== 'lua') return;
    const at = line !== null && line >= 1 && line <= state.doc.lines ? line : null;
    this.dispatchTo(key, [pausedEffect.of(at)]);
    if (at !== null && key === this.current) {
      this.view.dispatch({ effects: EditorView.scrollIntoView(state.doc.line(at).from, { y: 'center' }) });
    }
  }

  blank() {
    return EditorState.create({ doc: '', extensions: [theme, EditorState.readOnly.of(true), EditorView.editable.of(false)] });
  }

  /** Shows a file, opening it with `text` the first time. */
  open(key, text, lang) {
    if (this.current) this.states.set(this.current, this.view.state);
    let state = this.states.get(key);
    if (!state) {
      state = EditorState.create({ doc: text, extensions: this.extensions(lang, key) });
      this.states.set(key, state);
      this.languages.set(key, lang);
      // A new file has no breakpoints: only changes from here on are news (the app puts
      // back the ones it keeps right after opening).
      this.breakpoints.set(key, '');
    }
    this.view.setState(state);
    this.current = key;
    this.view.focus();
  }

  /** The current text of an open file, or null if it isn't open. */
  text(key) {
    if (key === this.current) return this.view.state.doc.toString();
    const state = this.states.get(key);
    return state ? state.doc.toString() : null;
  }

  close(key) {
    this.states.delete(key);
    this.languages.delete(key);
    this.breakpoints.delete(key);
    if (this.current === key) {
      this.current = null;
      this.view.setState(this.blank());
    }
  }

  /** Marks problems in the file on screen: [{ line, col, severity: 'error'|'warning', message }]. */
  setProblems(list) {
    if (!this.current) return;
    const doc = this.view.state.doc;
    const diagnostics = list.map((p) => {
      const line = doc.line(Math.min(Math.max(p.line, 1), doc.lines));
      const from = Math.min(line.from + Math.max(p.col - 1, 0), line.to);
      return { from, to: line.to, severity: p.severity, message: p.message };
    });
    this.view.dispatch(setDiagnostics(this.view.state, diagnostics));
  }

  /** Moves the cursor to a line and column (1-based) in the file on screen. */
  goTo(line, col) {
    const doc = this.view.state.doc;
    const target = doc.line(Math.min(Math.max(line, 1), doc.lines));
    const pos = Math.min(target.from + Math.max(col - 1, 0), target.to);
    this.view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    this.view.focus();
  }

  destroy() {
    this.view.destroy();
  }
}

window.CodeEditor = {
  create: (parent, onChange, onSave, complete, details, onBreakpoints) =>
    new Workspace(parent, onChange, onSave, complete ?? null, details ?? null, onBreakpoints ?? null),
};
