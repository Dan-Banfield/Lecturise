/* Lecturise widget runtime. Plain ES2020, no dependencies.
 *
 * Contract with the host application:
 *   out: window.parent.postMessage({lecturise:"progress", lecture, widget, state}, "*")
 *   out: window.parent.postMessage({lecturise:"toc", items:[{id, text}]}, "*")
 *   in:  window.postMessage({lecturise:"restore", progress:{<widget id>: state}})
 *   in:  window.postMessage({lecturise:"scroll", id})
 * Prose fields in widget props arrive as pre-rendered, trusted HTML; everything else is
 * inserted as text.
 */
(() => {
  "use strict";

  const LECTURE = document.body.dataset.lecture || "";
  const instances = new Map();

  // ---- helpers ---------------------------------------------------------

  function h(tag, attrs, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v == null || v === false) continue;
      if (k === "html") el.innerHTML = v;
      else if (k === "text") el.textContent = v;
      else if (k === "class") el.className = v;
      else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const kid of kids.flat()) {
      if (kid != null && kid !== false) el.append(kid);
    }
    return el;
  }

  function label(text) {
    return h("span", { class: "w-label", text });
  }

  function fmt(n) {
    if (!Number.isFinite(n)) return "—";
    return String(Number(n.toPrecision(5)));
  }

  function debounce(fn, ms) {
    let t = 0;
    return (...args) => {
      clearTimeout(t);
      t = setTimeout(() => fn(...args), ms);
    };
  }

  function post(message) {
    try {
      window.parent.postMessage(message, "*");
    } catch (_) {
      /* no host */
    }
  }

  function saver(id) {
    return (state) => post({ lecturise: "progress", lecture: LECTURE, widget: id, state });
  }

  // ---- safe expression evaluator (no eval, no Function) -------------------

  const FUNCS = {
    sin: [1, Math.sin],
    cos: [1, Math.cos],
    tan: [1, Math.tan],
    log: [1, Math.log10],
    log2: [1, Math.log2],
    ln: [1, Math.log],
    sqrt: [1, Math.sqrt],
    abs: [1, Math.abs],
    exp: [1, Math.exp],
    min: [-1, Math.min],
    max: [-1, Math.max],
  };
  const CONSTS = { pi: Math.PI, e: Math.E };

  function tokenize(src) {
    const out = [];
    const re = /\s*(?:(\d+\.?\d*(?:[eE][+-]?\d+)?|\.\d+(?:[eE][+-]?\d+)?)|([A-Za-z_][A-Za-z_0-9]*)|([-+*\/^(),]))/y;
    let pos = 0;
    while (pos < src.length) {
      if (/^\s*$/.test(src.slice(pos))) break;
      re.lastIndex = pos;
      const m = re.exec(src);
      if (!m) throw new Error("unexpected character at " + (pos + 1));
      if (m[1] !== undefined) out.push({ t: "num", v: parseFloat(m[1]) });
      else if (m[2] !== undefined) out.push({ t: "id", v: m[2] });
      else out.push({ t: "op", v: m[3] });
      pos = re.lastIndex;
    }
    return out;
  }

  /** Compiles `src` to `(env) => number`. `names` lists the variables allowed in env. */
  function compile(src, names) {
    const toks = tokenize(src);
    let i = 0;
    const peek = () => toks[i];
    const isOp = (v) => peek() && peek().t === "op" && peek().v === v;
    const expect = (v) => {
      if (!isOp(v)) throw new Error("expected " + v);
      i++;
    };

    function expr() {
      let left = term();
      while (isOp("+") || isOp("-")) {
        const plus = toks[i++].v === "+";
        const l = left;
        const r = term();
        left = plus ? (env) => l(env) + r(env) : (env) => l(env) - r(env);
      }
      return left;
    }
    function term() {
      let left = unary();
      while (isOp("*") || isOp("/")) {
        const times = toks[i++].v === "*";
        const l = left;
        const r = unary();
        left = times ? (env) => l(env) * r(env) : (env) => l(env) / r(env);
      }
      return left;
    }
    function unary() {
      if (isOp("-")) {
        i++;
        const x = unary();
        return (env) => -x(env);
      }
      if (isOp("+")) {
        i++;
        return unary();
      }
      return power();
    }
    function power() {
      const base = atom();
      if (isOp("^")) {
        i++;
        const exp = unary();
        return (env) => Math.pow(base(env), exp(env));
      }
      return base;
    }
    function atom() {
      const tok = toks[i++];
      if (!tok) throw new Error("unexpected end");
      if (tok.t === "num") return () => tok.v;
      if (tok.t === "op" && tok.v === "(") {
        const inner = expr();
        expect(")");
        return inner;
      }
      if (tok.t === "id") {
        if (isOp("(")) {
          const fn = Object.hasOwn(FUNCS, tok.v) ? FUNCS[tok.v] : undefined;
          if (!fn) throw new Error("unknown function " + tok.v);
          i++;
          const args = [];
          if (!isOp(")")) {
            args.push(expr());
            while (isOp(",")) {
              i++;
              args.push(expr());
            }
          }
          expect(")");
          if (fn[0] >= 0 && args.length !== fn[0]) throw new Error(tok.v + " takes " + fn[0] + " argument");
          if (fn[0] < 0 && args.length === 0) throw new Error(tok.v + " needs arguments");
          return (env) => fn[1](...args.map((a) => a(env)));
        }
        if (Object.prototype.hasOwnProperty.call(CONSTS, tok.v) && !names.includes(tok.v)) {
          return () => CONSTS[tok.v];
        }
        if (!names.includes(tok.v)) throw new Error("unknown name " + tok.v);
        return (env) => env[tok.v];
      }
      throw new Error("unexpected " + tok.v);
    }

    const root = expr();
    if (i < toks.length) throw new Error("unexpected " + toks[i].v);
    return root;
  }

  // ---- calibration summary --------------------------------------------------

  const summary = {
    answers: new Map(), // key -> {conf, correct}
    pretests: [],
    root: null,
    record(key, entry) {
      if (entry) this.answers.set(key, entry);
      else this.answers.delete(key);
      this.paint();
    },
    paint() {
      if (!this.root) return;
      const wrap = this.root.querySelector(".cal-wrap");
      if (!wrap) return;
      wrap.textContent = "";
      const rows = [
        [1, "Guessing"],
        [2, "Fairly sure"],
        [3, "Certain"],
      ];
      const all = [...this.answers.values()];
      if (all.length === 0) {
        wrap.append(h("p", { class: "w-note", text: "Answer the quiz questions above to see how well your confidence matches your results." }));
        return;
      }
      const cal = h("div", { class: "cal" });
      for (const [level, name] of rows) {
        const mine = all.filter((a) => a.conf === level);
        const right = mine.filter((a) => a.correct).length;
        const pct = mine.length ? Math.round((100 * right) / mine.length) : 0;
        const bar = h("span", {});
        bar.style.width = pct + "%";
        cal.append(
          h("div", { class: "cal-row" }, h("span", { text: name }), h("div", { class: "cal-bar" }, bar), h("span", { class: "n", text: mine.length ? right + " of " + mine.length : "none yet" })),
        );
      }
      wrap.append(cal);
      const sure = all.filter((a) => a.conf === 3);
      const unsure = all.filter((a) => a.conf === 1);
      const rate = (xs) => xs.filter((a) => a.correct).length / xs.length;
      let msg = "Your confidence is lining up with your results.";
      if (sure.length && rate(sure) < 0.7) msg = "Some answers you were certain about were wrong. Those are the best things to revisit.";
      else if (unsure.length >= 2 && rate(unsure) >= 0.8) msg = "You knew more than you thought. Trust your reasoning a little more.";
      wrap.append(h("p", { class: "w-note", text: msg }));
    },
    mount(root) {
      this.root = root;
      if (this.answers.size === 0 && this.pretests.length === 0 && !document.querySelector('.w[data-kind="quiz"],.w[data-kind="mixed"]')) return;
      const card = h("section", { class: "end-card" }, h("h2", { text: "Check your calibration" }));
      if (this.pretests.length) {
        const btn = h("button", { class: "btn", type: "button", text: "Reveal pretest answers" });
        const note = h("p", { class: "w-note", text: "Finished reading? Reveal the answers to the pretest questions from earlier." });
        btn.addEventListener("click", () => {
          this.pretests.forEach((p) => p.reveal());
          btn.disabled = true;
          btn.textContent = "Pretest answers revealed";
        });
        this.pretestButton = btn;
        card.append(note, h("div", { class: "w-row" }, btn));
      }
      card.append(h("div", { class: "cal-wrap" }));
      root.append(card);
      this.paint();
    },
  };

  // ---- multiple choice ------------------------------------------------------

  const CONF_LEVELS = [
    [1, "Guessing"],
    [2, "Fairly sure"],
    [3, "Certain"],
  ];

  /**
   * One question. mode "answer": choose, rate confidence, then see feedback.
   * mode "guess": choose only; feedback appears when reveal() is called.
   */
  function question(q, mode, onChange) {
    const s = { choice: null, conf: null, revealed: false };
    const optEls = q.options.map((html, i) =>
      h(
        "button",
        { class: "opt", type: "button", "aria-pressed": "false", onclick: () => choose(i) },
        h("span", { class: "mark", "aria-hidden": "true" }),
        h("span", { class: "txt", html }),
        h("span", { class: "why", html: q.explanations[i], hidden: true }),
      ),
    );
    const confRow = h("div", { class: "conf", hidden: true }, "How sure are you?");
    for (const [level, name] of CONF_LEVELS) {
      confRow.append(h("button", { class: "btn ghost", type: "button", text: name, onclick: () => rate(level) }));
    }
    const verdict = h("div", { class: "verdict", hidden: true, role: "status" });
    const el = h("div", { class: "q" }, h("div", { class: "q-text", html: q.question }), h("div", { class: "opts" }, optEls), confRow, verdict);

    function paint() {
      optEls.forEach((b, i) => {
        const picked = s.choice === i;
        b.setAttribute("aria-pressed", String(picked));
        b.disabled = s.revealed;
        b.classList.toggle("correct", s.revealed && i === q.answer);
        b.classList.toggle("wrong", s.revealed && picked && i !== q.answer);
        b.querySelector(".mark").textContent = s.revealed ? (i === q.answer ? "✓" : picked ? "✗" : "") : "";
        b.querySelector(".why").hidden = !s.revealed;
      });
      confRow.hidden = !(mode === "answer" && s.choice !== null && !s.revealed);
      verdict.hidden = !s.revealed;
      if (s.revealed) {
        const ok = s.choice === q.answer;
        verdict.className = "verdict " + (ok ? "ok" : "no");
        verdict.textContent = s.choice === null ? "No answer chosen. The correct option is marked." : ok ? "Correct." : "Not quite. The correct option is marked.";
      }
    }
    function report() {
      if (mode === "answer" && s.revealed && s.conf) onChange(s, { conf: s.conf, correct: s.choice === q.answer });
      else onChange(s, null);
    }
    function choose(i) {
      if (s.revealed) return;
      s.choice = i;
      paint();
      report();
    }
    function rate(level) {
      s.conf = level;
      s.revealed = true;
      paint();
      report();
    }
    paint();
    return {
      el,
      state: () => ({ ...s }),
      apply(st) {
        s.choice = Number.isInteger(st.choice) && st.choice < q.options.length ? st.choice : null;
        s.conf = st.conf || null;
        s.revealed = !!st.revealed;
        paint();
        if (mode === "answer" && s.revealed && s.conf) onChange(s, { conf: s.conf, correct: s.choice === q.answer }, true);
      },
      reveal() {
        s.revealed = true;
        paint();
        report();
      },
      revealed: () => s.revealed,
    };
  }

  function questionSet(el, props, api, mode, title, intro) {
    const qs = props.questions || [props];
    const multi = !!props.questions;
    const save = () => api.save({ qs: views.map((v) => v.state()) });
    const views = qs.map((q, i) =>
      question(q, mode, (_state, entry, silent) => {
        if (mode === "answer") summary.record(api.id + ":" + i, entry);
        if (!silent) save();
      }),
    );
    el.append(label(title));
    if (intro) el.append(h("p", { class: "w-note", text: intro }));
    views.forEach((v, i) => {
      if (multi && qs.length > 1) v.el.prepend(h("div", { class: "w-note", text: "Question " + (i + 1) + " of " + qs.length }));
      el.append(v.el);
    });
    const inst = {
      apply(st) {
        (st.qs || []).forEach((s, i) => views[i] && views[i].apply(s || {}));
      },
    };
    if (mode === "guess") {
      summary.pretests.push({
        reveal() {
          views.forEach((v) => v.reveal());
        },
      });
      inst.apply = (st) => {
        (st.qs || []).forEach((s, i) => views[i] && views[i].apply(s || {}));
        if (views.every((v) => v.revealed()) && summary.pretestButton) {
          summary.pretestButton.disabled = true;
          summary.pretestButton.textContent = "Pretest answers revealed";
        }
      };
    }
    return inst;
  }

  // ---- widgets ----------------------------------------------------------------

  const WIDGETS = {
    quiz: (el, p, api) => questionSet(el, p, api, "answer", "Quiz"),
    mixed: (el, p, api) => questionSet(el, p, api, "answer", "Mixed practice"),
    pretest: (el, p, api) =>
      questionSet(el, p, api, "guess", "Pretest", "Take a guess before you read on. It is fine to be wrong; the answers unlock at the end of the lecture."),

    explain(el, p, api) {
      const area = h("textarea", { "aria-label": "Your explanation", placeholder: "Explain it in your own words…" });
      const btn = h("button", { class: "btn", type: "button", text: "Compare with model answer", disabled: true });
      const model = h("div", { class: "model", hidden: true }, label("Model answer"), h("div", { html: p.model_answer }));
      let shown = false;
      const save = () => api.save({ text: area.value, shown });
      const saveSoon = debounce(save, 400);
      area.addEventListener("input", () => {
        btn.disabled = area.value.trim() === "";
        saveSoon();
      });
      btn.addEventListener("click", () => {
        shown = true;
        model.hidden = false;
        save();
      });
      el.append(label("Explain it"), h("div", { class: "w-title", html: p.prompt }), area, h("div", { class: "w-row" }, btn), model);
      return {
        apply(st) {
          area.value = typeof st.text === "string" ? st.text : "";
          btn.disabled = area.value.trim() === "";
          shown = !!st.shown;
          model.hidden = !shown;
        },
      };
    },

    worked(el, p, api) {
      const steps = p.steps || [];
      const faded = p.faded || [];
      let shown = steps.length ? 1 : 0;
      const fadedState = faded.map(() => ({ v: "", r: false }));
      const list = h("ol", { class: "steps" });
      const next = h("button", { class: "btn", type: "button" });
      const fadedBox = h("div", { hidden: true });
      const save = () => api.save({ shown, faded: fadedState });

      function paint(fresh) {
        list.textContent = "";
        steps.slice(0, shown).forEach((html, i) => list.append(h("li", { html, class: fresh && i === shown - 1 ? "fresh" : "" })));
        const done = shown >= steps.length;
        next.hidden = done;
        next.textContent = "Next step (" + shown + " of " + steps.length + ")";
        fadedBox.hidden = !(done && faded.length);
      }
      next.addEventListener("click", () => {
        shown = Math.min(steps.length, shown + 1);
        paint(true);
        save();
      });

      if (faded.length) {
        fadedBox.append(h("div", { class: "w-title", text: "Your turn" }), h("p", { class: "w-note", text: "Fill in what is missing, then check yourself." }));
        faded.forEach((step, i) => {
          const box = h("div", { class: "faded-step" }, h("div", { html: step.text }));
          if (step.blank != null) {
            const input = h("input", { type: "text", "aria-label": "Your answer", placeholder: "Your answer" });
            const answer = h("span", { class: "answer", hidden: true });
            const btn = h("button", { class: "btn ghost", type: "button", text: "Reveal" });
            const reveal = () => {
              fadedState[i].r = true;
              const match = input.value.trim().toLowerCase() === String(step.blank).trim().toLowerCase();
              answer.textContent = (match ? "✓ " : "Answer: ") + step.blank;
              answer.hidden = false;
              input.disabled = true;
              btn.hidden = true;
            };
            input.addEventListener("input", () => {
              fadedState[i].v = input.value;
              save();
            });
            btn.addEventListener("click", () => {
              reveal();
              save();
            });
            box.append(h("div", { class: "w-row" }, input, btn, answer));
            box._apply = (st) => {
              input.value = st.v || "";
              fadedState[i].v = input.value;
              if (st.r) reveal();
            };
          }
          fadedBox.append(box);
        });
      }
      el.append(label("Worked example"), h("div", { class: "w-title", html: p.title }), list, h("div", { class: "w-row" }, next), fadedBox);
      paint(false);
      return {
        apply(st) {
          if (Number.isInteger(st.shown)) shown = Math.max(steps.length ? 1 : 0, Math.min(steps.length, st.shown));
          paint(false);
          const boxes = fadedBox.querySelectorAll(".faded-step");
          (st.faded || []).forEach((s, i) => boxes[i] && boxes[i]._apply && boxes[i]._apply(s || {}));
        },
      };
    },

    primer(el, p, api) {
      const details = h(
        "details",
        { class: "primer" },
        h("summary", {}, h("span", { class: "badge", text: "Prerequisite" }), h("span", { html: p.title })),
        h("div", { class: "primer-body", html: p.body }),
      );
      details.addEventListener("toggle", () => api.save({ open: details.open }));
      el.append(details);
      return {
        apply(st) {
          details.open = !!st.open;
        },
      };
    },

    slider(el, p, api) {
      const names = p.vars.map((v) => v.name);
      const plotX = p.plot ? p.plot.x : null;
      const allowed = plotX && !names.includes(plotX) ? names.concat(plotX) : names;
      let fn = null;
      let error = null;
      try {
        fn = compile(p.expr, allowed);
      } catch (err) {
        error = err.message;
      }
      const values = Object.fromEntries(p.vars.map((v) => [v.name, v.value]));
      const outs = {};
      const inputs = {};
      const rows = h("div", {});
      for (const v of p.vars) {
        const input = h("input", { type: "range", min: v.min, max: v.max, step: v.step, value: v.value, "aria-label": v.name });
        const out = h("output", { text: fmt(v.value) });
        outs[v.name] = out;
        inputs[v.name] = input;
        input.addEventListener("input", () => {
          values[v.name] = parseFloat(input.value);
          out.textContent = fmt(values[v.name]);
          update();
        });
        input.addEventListener("change", () => api.save({ vars: { ...values } }));
        rows.append(h("div", { class: "var" }, h("label", { text: v.name }), input, out));
      }
      const result = h("output", { "aria-live": "polite" });
      const plotBox = h("div", {});
      el.append(label("Explore"), rows, h("div", { class: "result" }, h("span", { html: p.label }), "=", result), plotBox);

      function evalAt(env) {
        try {
          return fn(env);
        } catch (_) {
          return NaN;
        }
      }
      function update() {
        result.textContent = error ? "invalid expression (" + error + ")" : fmt(evalAt(values));
        if (p.plot && fn) drawPlot();
      }
      function drawPlot() {
        const { x, from, to } = p.plot;
        const N = 160;
        const pts = [];
        for (let k = 0; k <= N; k++) {
          const xv = from + ((to - from) * k) / N;
          const yv = evalAt({ ...values, [x]: xv });
          pts.push([xv, Number.isFinite(yv) ? yv : null]);
        }
        const ys = pts.map((q) => q[1]).filter((y) => y !== null);
        if (!ys.length) {
          plotBox.textContent = "";
          return;
        }
        let lo = Math.min(...ys);
        let hi = Math.max(...ys);
        if (lo === hi) {
          lo -= 1;
          hi += 1;
        }
        const pad = (hi - lo) * 0.08;
        lo -= pad;
        hi += pad;
        const W = 600;
        const H = 220;
        const M = 28;
        const sx = (xv) => M + ((xv - from) / (to - from)) * (W - 2 * M);
        const sy = (yv) => H - M - ((yv - lo) / (hi - lo)) * (H - 2 * M);
        let d = "";
        let pen = false;
        for (const [xv, yv] of pts) {
          if (yv === null) {
            pen = false;
            continue;
          }
          d += (pen ? "L" : "M") + sx(xv).toFixed(1) + " " + sy(yv).toFixed(1);
          pen = true;
        }
        const NS = "http://www.w3.org/2000/svg";
        const svg = document.createElementNS(NS, "svg");
        svg.setAttribute("class", "plot");
        svg.setAttribute("viewBox", "0 0 " + W + " " + H);
        svg.setAttribute("role", "img");
        svg.setAttribute("aria-label", "Plot of " + p.expr + " against " + x);
        const add = (tag, attrs, text) => {
          const n = document.createElementNS(NS, tag);
          for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
          if (text !== undefined) n.textContent = text;
          svg.append(n);
        };
        const ax = Math.min(Math.max(sx(0), M), W - M);
        const ay = Math.min(Math.max(sy(0), M), H - M);
        add("line", { class: "axis", x1: M, y1: ay, x2: W - M, y2: ay });
        add("line", { class: "axis", x1: ax, y1: M, x2: ax, y2: H - M });
        add("path", { class: "curve", d });
        if (Object.prototype.hasOwnProperty.call(values, x)) {
          const cy = evalAt(values);
          if (Number.isFinite(cy)) add("circle", { class: "dot", cx: sx(values[x]).toFixed(1), cy: sy(cy).toFixed(1), r: 5 });
        }
        add("text", { x: M, y: H - 8 }, fmt(from));
        add("text", { x: W - M, y: H - 8, "text-anchor": "end" }, fmt(to) + "  (" + x + ")");
        add("text", { x: 4, y: M }, fmt(hi));
        add("text", { x: 4, y: H - M }, fmt(lo));
        plotBox.replaceChildren(svg);
      }
      update();
      return {
        apply(st) {
          for (const [name, v] of Object.entries(st.vars || {})) {
            if (inputs[name] && Number.isFinite(v)) {
              inputs[name].value = v;
              values[name] = parseFloat(inputs[name].value);
              outs[name].textContent = fmt(values[name]);
            }
          }
          update();
        },
      };
    },

    diagram(el, p, api) {
      const holder = h("div", { class: "diagram-body", "aria-busy": "true" });
      const fig = h("figure", { class: "diagram" }, holder);
      if (p.caption) fig.append(h("figcaption", { html: p.caption }));
      el.append(fig);
      const fallback = (why) => {
        holder.replaceChildren(h("p", { class: "w-note", text: why }), h("pre", {}, h("code", { text: p.mermaid })));
        holder.removeAttribute("aria-busy");
      };
      diagramQueue = diagramQueue.then(async () => {
        if (typeof mermaid === "undefined") return fallback("Diagram renderer unavailable.");
        try {
          if (!diagramReady) {
            const root = document.documentElement;
            const dark = root.dataset.theme ? root.dataset.theme === "dark" : matchMedia("(prefers-color-scheme: dark)").matches;
            mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: dark ? "dark" : "default" });
            diagramReady = true;
          }
          const { svg } = await mermaid.render("mmd-" + api.id, p.mermaid);
          holder.innerHTML = svg;
          holder.removeAttribute("aria-busy");
        } catch (err) {
          fallback("This diagram could not be drawn.");
        }
      });
    },

    flashcards(el, p, api) {
      const flipped = new Set();
      const count = h("span", { class: "w-note" });
      const grid = h("div", { class: "cards" });
      const buttons = new Map();
      const paint = () => {
        count.textContent = flipped.size + " of " + p.cards.length + " flipped";
        buttons.forEach((b, id) => b.setAttribute("aria-pressed", String(flipped.has(id))));
      };
      for (const c of p.cards) {
        const btn = h(
          "button",
          { class: "fc", type: "button", "aria-pressed": "false", "aria-label": "Flashcard, press to flip" },
          h("div", { class: "fc-inner" }, h("div", { class: "fc-face fc-front", html: c.front }), h("div", { class: "fc-face fc-back", html: c.back })),
        );
        btn.addEventListener("click", () => {
          if (flipped.has(c.id)) flipped.delete(c.id);
          else flipped.add(c.id);
          paint();
          api.save({ flipped: [...flipped] });
        });
        buttons.set(c.id, btn);
        grid.append(btn);
      }
      el.append(label("Flashcards"), " ", count, grid);
      paint();
      return {
        apply(st) {
          flipped.clear();
          (st.flipped || []).forEach((id) => buttons.has(id) && flipped.add(id));
          paint();
        },
      };
    },

    callout(el, p) {
      const style = ["note", "warning", "misconception", "example"].includes(p.style) ? p.style : "note";
      el.classList.add("callout", style);
      const names = { note: "Note", warning: "Warning", misconception: "Common misconception", example: "Example" };
      el.append(p.title ? h("div", { class: "w-title", html: p.title }) : h("div", { class: "w-title", text: names[style] }), h("div", { html: p.body }));
    },

    sandbox(el, p) {
      const csp =
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-src 'self' about: data:\">";
      el.classList.add("sandbox");
      el.innerHTML = '<iframe sandbox="allow-scripts" title="Interactive demo"></iframe>';
      const frame = el.firstChild;
      frame.style.height = p.height + "px";
      frame.srcdoc = csp + p.html;
    },
  };

  let diagramQueue = Promise.resolve();
  let diagramReady = false;

  // ---- boot -------------------------------------------------------------------

  document.querySelectorAll(".w[data-kind]").forEach((el) => {
    const kind = el.dataset.kind;
    const id = el.dataset.id;
    try {
      const props = JSON.parse(el.dataset.props || "{}");
      const build = WIDGETS[kind];
      if (!build) throw new Error("unknown widget " + kind);
      const inst = build(el, props, { id, save: saver(id) });
      if (inst) instances.set(id, inst);
    } catch (err) {
      el.className = "w-error";
      el.textContent = "Widget " + kind + " could not be displayed.";
    }
  });

  const end = document.getElementById("lec-end");
  if (end) summary.mount(end);

  window.addEventListener("message", (event) => {
    if (event.source !== window && event.source !== window.parent) return;
    const data = event.data;
    if (data && data.lecturise === "scroll" && typeof data.id === "string") {
      const target = document.getElementById(data.id);
      if (target) target.scrollIntoView({ block: "start" });
      return;
    }
    if (!data || data.lecturise !== "restore" || typeof data.progress !== "object" || !data.progress) return;
    for (const [id, state] of Object.entries(data.progress)) {
      const inst = instances.get(id);
      if (!inst || !state || typeof state !== "object") continue;
      try {
        inst.apply(state);
      } catch (_) {
        /* ignore malformed saved state */
      }
    }
  });

  const items = [...document.querySelectorAll(".doc h2[id]")].map((n) => ({ id: n.id, text: n.textContent }));
  post({ lecturise: "toc", items });
})();
