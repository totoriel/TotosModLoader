// The in-app code editor (CodeMirror 6), exposed to the Rust UI as `window.CodeEditor`.
// Build with `npm run build` in this folder; the output is public/editor/code-editor.js.
//
// One editor view shows one file at a time. Each open file keeps its own
// state (text, undo history, selection), so switching tabs loses nothing.

import { EditorState } from '@codemirror/state';
import {
  EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter,
  drawSelection, dropCursor, rectangularSelection, crosshairCursor, highlightSpecialChars,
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
import { csharp } from '@codemirror/legacy-modes/mode/clike';
import { toml } from '@codemirror/legacy-modes/mode/toml';
import { properties } from '@codemirror/legacy-modes/mode/properties';
import { tags as t } from '@lezer/highlight';

function language(name) {
  switch (name) {
    case 'csharp': return StreamLanguage.define(csharp);
    case 'json': return json();
    case 'markdown': return markdown();
    case 'xml': return xml();
    case 'toml': return StreamLanguage.define(toml);
    case 'ini': return StreamLanguage.define(properties);
    default: return [];
  }
}

// Colors match the app's theme (styles.css).
const theme = EditorView.theme({
  '&': { height: '100%', color: '#e8eaef', backgroundColor: '#12151b', fontSize: '13px' },
  '.cm-scroller': { fontFamily: '"Cascadia Mono", Consolas, monospace', lineHeight: '1.6' },
  '.cm-content': { caretColor: '#a99cff', padding: '10px 0' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: '#a99cff', borderLeftWidth: '2px' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, ::selection':
    { backgroundColor: 'rgb(139 124 246 / 0.32)' },
  '.cm-activeLine': { backgroundColor: 'rgb(255 255 255 / 0.03)' },
  '.cm-gutters': { backgroundColor: '#12151b', color: '#5d6574', border: 'none' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: '#b9b0fb' },
  '.cm-foldPlaceholder': { backgroundColor: '#1d222b', border: 'none', color: '#8a93a3' },
  '.cm-matchingBracket': { backgroundColor: 'rgb(139 124 246 / 0.25)', outline: 'none' },
  '.cm-searchMatch': { backgroundColor: 'rgb(240 192 112 / 0.25)' },
  '.cm-searchMatch.cm-searchMatch-selected': { backgroundColor: 'rgb(240 192 112 / 0.45)' },
  '.cm-selectionMatch': { backgroundColor: 'rgb(255 255 255 / 0.08)' },
  '.cm-panels': { backgroundColor: '#161a21', color: '#e8eaef' },
  '.cm-panels.cm-panels-bottom': { borderTop: '1px solid #242a34' },
  '.cm-panel input, .cm-panel button': { fontFamily: 'inherit' },
  '.cm-textfield': { backgroundColor: '#0e1014', border: '1px solid #242a34', borderRadius: '6px', color: '#e8eaef' },
  '.cm-button': { backgroundImage: 'none', backgroundColor: '#1d222b', border: '1px solid #242a34', borderRadius: '6px', color: '#e8eaef' },
  '.cm-tooltip': { backgroundColor: '#1b2029', border: '1px solid #242a34', borderRadius: '8px' },
  '.cm-tooltip-autocomplete > ul': { fontFamily: '"Cascadia Mono", Consolas, monospace', maxHeight: '18em' },
  '.cm-tooltip-autocomplete > ul > li': { padding: '2px 8px' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'rgb(139 124 246 / 0.3)', color: '#fff' },
  '.cm-completionDetail': { color: '#8a93a3', fontStyle: 'normal', marginLeft: '1em' },
  '.cm-completionMatchedText': { color: '#c4b8ff', textDecoration: 'none', fontWeight: '700' },
  '.cm-tooltip.cm-completionInfo': { padding: '8px 10px', maxWidth: '420px' },
  '.cm-completion-docs': { whiteSpace: 'pre-wrap', fontFamily: '"Cascadia Mono", Consolas, monospace', fontSize: '12px', color: '#cdd3dd' },
  '.cm-completionIcon': { opacity: '0.8' },
  '.cm-diagnostic-error': { borderLeftColor: '#f08080' },
  '.cm-diagnostic-warning': { borderLeftColor: '#f0c070' },
}, { dark: true });

const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.modifier, t.operatorKeyword, t.controlKeyword], color: '#c4a7ff' },
  { tag: [t.string, t.special(t.string), t.regexp], color: '#a8dba0' },
  { tag: [t.comment, t.lineComment, t.blockComment], color: '#5f6b7d', fontStyle: 'italic' },
  { tag: [t.number, t.bool, t.null, t.atom], color: '#f2b880' },
  { tag: [t.typeName, t.className, t.namespace], color: '#7fc8ff' },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: '#82e0d0' },
  { tag: [t.propertyName, t.attributeName], color: '#9fc0ff' },
  { tag: [t.tagName, t.angleBracket], color: '#e4889f' },
  { tag: [t.meta, t.annotation, t.processingInstruction], color: '#e0a3ff' },
  { tag: t.heading, color: '#ffffff', fontWeight: '700' },
  { tag: t.link, color: '#b9b0fb', textDecoration: 'underline' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: t.strong, fontWeight: '700' },
  { tag: t.invalid, color: '#f08080' },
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

class Workspace {
  /**
   * @param {HTMLElement} parent where the editor goes
   * @param {(key: string) => void} onChange called when an open file's text changes
   * @param {(key: string) => void} onSave called on Ctrl+S
   * @param {null | ((key: string, text: string, line: number, ch: number, invoked: boolean) => Promise<Array | null>)} complete
   *   code suggestions at a position (0-based line, UTF-16 column); null while unavailable
   * @param {null | ((key: string, item: string) => Promise<string | null>)} details a suggestion's signature and docs
   */
  constructor(parent, onChange, onSave, complete, details) {
    this.states = new Map();
    this.languages = new Map();
    this.current = null;
    this.onChange = onChange;
    this.onSave = onSave;
    this.complete = complete;
    this.details = details;
    this.view = new EditorView({ parent, state: this.blank() });
  }

  isCSharp() {
    return this.current !== null && this.languages.get(this.current) === 'csharp';
  }

  /** Suggestions from the C# language server, or words from the file while it isn't ready. */
  async codeSuggestions(context) {
    if (!this.isCSharp() || !this.complete) return null;
    const key = this.current;
    const word = context.matchBefore(/[A-Za-z_][A-Za-z0-9_]*/);
    const from = word ? word.from : context.pos;
    const afterDot = context.state.sliceDoc(from - 1, from) === '.';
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
    if (!items) return afterDot ? null : completeAnyWord(context);
    return {
      from,
      validFor: /^[A-Za-z0-9_]*$/,
      options: items.map((item) => ({
        label: item.label,
        type: KIND[item.kind] ?? 'text',
        apply: item.insert !== item.label ? item.insert : undefined,
        info: item.key && this.details ? () => this.describe(key, item.key) : undefined,
      })),
    };
  }

  /** The modding snippets, where a new word starts in C#. */
  snippets(context) {
    if (!this.isCSharp()) return null;
    const word = context.matchBefore(/\w+/);
    if (!word && !context.explicit) return null;
    const from = word ? word.from : context.pos;
    if (context.state.sliceDoc(from - 1, from) === '.') return null;
    return { from, options: MOD_SNIPPETS, validFor: /^\w*$/ };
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
      drawSelection(), dropCursor(), EditorState.allowMultipleSelections.of(true), indentOnInput(),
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
      }),
      theme, language(lang),
    ];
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
  create: (parent, onChange, onSave, complete, details) =>
    new Workspace(parent, onChange, onSave, complete ?? null, details ?? null),
};
