const byId = id => document.getElementById(id);
const project = byId("project");
const asOf = byId("as-of");
const knownBy = byId("known-by");
const messages = byId("messages");
const answers = byId("answers");
const status = byId("status");
const projectStorage = "gregs-memory-2027:project";
const dateFormat = new Intl.DateTimeFormat("en-US", {
  month: "short", day: "numeric", year: "numeric", timeZone: "UTC",
});
const formatDate = iso => dateFormat.format(new Date(iso + "T00:00:00Z"));
const title = value => value.replace(/^default\.language\./, "Default language for ")
  .replace(/[_.-]/g, " ").replace(/^./, x => x.toUpperCase());
const stamp = source => source.source_id + " · v" + source.revision;
const filtered = () => Boolean(asOf.value || knownBy.value);

let snapshot, selectedKey, activeSource, poll, retryCapture;
let generation = 0;
let writing = false;

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  const use = document.createElementNS(ns, "use");
  svg.setAttribute("aria-hidden", "true");
  use.setAttribute("href", "#icon-" + name);
  svg.append(use);
  return svg;
}

function action(name, label, handler) {
  const button = element("button", "icon");
  button.setAttribute("aria-label", label);
  button.title = label;
  button.append(icon(name));
  button.addEventListener("click", handler);
  return button;
}

function reference(source) {
  const label = element("span", "reference", stamp(source));
  if (/^m-[a-f0-9-]{36}$/.test(source.source_id)) {
    label.title = stamp(source);
    label.textContent = source.source_id.slice(0, 10) + "… · v" + source.revision;
  }
  return label;
}

function sourcePath(origin) {
  const line = element("div", "path");
  const names = [origin.app, origin.project || "No project", origin.conversation];
  for (const [index, name] of names.entries()) {
    if (index) line.append(element("span", "separator", "›"));
    line.append(element("bdi", "", name));
  }
  return line;
}

function identifiers(origin, item) {
  const list = element("dl", "identifiers");
  function field(label, value, id) {
    const entry = element("dd");
    entry.append(element("bdi", "", value));
    if (id) entry.append(element("bdi", "identifier", id));
    list.append(element("dt", "", label), entry);
  }
  field("App", origin.app);
  field("Workspace", origin.workspace, origin.workspace_id);
  field("Project", origin.project || "No project", origin.project_id);
  field("Conversation", origin.conversation, origin.conversation_id);
  if (origin.turn_id) field("Turn", origin.turn_id);
  field("Message ID", origin.message_id);
  if (origin.sent_at) field("Original time", origin.sent_at.replace("T", " ").replace("Z", " UTC"));
  if (item) {
    field("Lab project", item.project);
    field("Source ID", item.source_id);
    field("Revision", item.revision);
    field("Said on", formatDate(item.said_on));
    field("Learned on", formatDate(item.learned_on));
  }
  return list;
}

function sourceDetails(item, metadata) {
  const { origin, references = [] } = item;
  const details = element("details", "source-details");
  const summary = element("summary");
  const count = references.length;
  const related = count + (count === 1 ? " related reference" : " related references");
  const label = "Source details" + (count ? " · " + related : "");
  if (metadata) {
    metadata.append(element("bdi", "app-name", origin.app));
    summary.append(metadata);
    summary.className = "message-source";
  } else {
    summary.append(element("span", "", label));
  }
  summary.append(icon("down"));
  const description = metadata
    ? [stamp(item), formatDate(item.said_on), origin.app, label].join(", ")
    : label + " for " + stamp(item);
  summary.setAttribute("aria-label", description);
  details.append(summary, identifiers(origin, item));
  if (count) {
    const shared = element("div", "related");
    shared.append(element("strong", "", related),
      element("p", "", "Each reference points to the same revision. This source counts once."));
    for (const other of references) shared.append(identifiers(other));
    details.append(shared);
  }
  return details;
}

async function api(name, data) {
  const response = await fetch("/api/" + name, {
    cache: "no-store",
    ...(data && {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-GM-Lab": "1" },
      body: JSON.stringify(data),
    }),
  });
  const body = await response.json();
  if (!response.ok) throw new Error(body.error || "The local service could not complete this request.");
  return body;
}

function drawMessages() {
  messages.replaceChildren();
  if (!snapshot.evidence.length) {
    messages.append(element("li", "empty", snapshot.pending
      ? "Processing the conversation…"
      : filtered() ? "No visible messages for these dates." : "No messages are visible in this project."));
  }
  for (const item of snapshot.evidence) {
    const row = element("li", "message");
    row.tabIndex = -1;
    row.dataset.source = stamp(item);
    row.setAttribute("aria-label", "Source " + stamp(item) + " from " + item.speaker);
    const name = element("div", "who");
    name.append(element("strong", "", item.speaker), element("span", "role", title(item.role)));
    const avatar = element("span", "avatar " + item.role, [...item.speaker.trim()][0]?.toUpperCase());
    avatar.setAttribute("aria-hidden", "true");
    const body = element("div", "body");
    const dates = element("span", "meta");
    dates.append(reference(item), element("span", "", formatDate(item.said_on)));
    if (item.learned_on !== item.said_on) {
      dates.append(element("span", "", "Learned " + formatDate(item.learned_on)));
    }
    if (!item.claims.length && !snapshot.pending) {
      dates.append(element("span", "", "No recognized claim"));
    }
    body.append(name, element("p", "utterance", item.text), item.origin ? sourceDetails(item, dates) : dates);
    const tools = element("div", "tools");
    const edit = action("edit", "Edit message " + stamp(item), () => openEditor(item));
    const fromIntake = snapshot.project.startsWith("sim-");
    edit.disabled = fromIntake || filtered() || snapshot.pending > 0;
    if (edit.disabled) edit.title = fromIntake ? "Use the original synthetic stream to make changes"
      : filtered() ? "Choose Latest to edit" : "Waiting for the latest revision";
    tools.append(edit, action("restrict", "Restrict source " + item.source_id, () => {
      activeSource = item;
      byId("restriction-description").textContent =
        "Remove access to " + item.speaker + "’s message " + item.source_id + " in " + item.project + "?";
      openDialog("restriction");
    }));
    row.append(avatar, body, tools);
    messages.append(row);
  }
}

function sourceButton(source, kind, value) {
  const label = "Show " + source.speaker + "’s " + kind + " in " + stamp(source);
  const button = action("refer", label, () => {
    const row = [...messages.children].find(node => node.dataset.source === stamp(source));
    if (!row) return;
    row.focus({ preventScroll: true });
    row.scrollIntoView({ block: "center" });
  });
  button.className = "citation";
  const detail = value && kind !== "open" ? " · " + value : "";
  button.append(reference(source),
    element("span", "", source.speaker + " · " + title(kind) + detail));
  return button;
}

function history(key) {
  const details = element("details", "history");
  const heading = element("summary");
  heading.append(icon("clock"), "Evidence history", icon("down"));
  const list = element("ol");
  for (const item of snapshot.evidence) {
    for (const claim of item.claims.filter(claim => claim.key === key)) {
      const line = element("li");
      const timing = ["Said " + formatDate(item.said_on)];
      if (item.learned_on !== item.said_on) timing.push("Learned " + formatDate(item.learned_on));
      if (claim.effective_on && claim.effective_on !== item.said_on) {
        timing.push("Effective " + formatDate(claim.effective_on));
      }
      line.append(element("span", "meta", timing.join(" · ")), sourceButton(item, claim.kind, claim.value));
      list.append(line);
    }
  }
  if (!list.childElementCount) return null;
  details.append(heading, list);
  if (snapshot.evidence.some(item => item.revision > 1 && item.claims.some(claim => claim.key === key))) {
    details.append(element("p", "meta", "Each source shows its latest visible revision. An earlier Known by date may reveal an older version."));
  }
  return details;
}

function explanation(answer) {
  const panel = element("div", "explanation");
  if (answer.effective_on) {
    panel.append(element("span", "meta", "Effective " + formatDate(answer.effective_on)));
  }
  if (answer.reason) {
    const reason = element("p", "reason");
    reason.append(element("strong", "", "Reason given"), " · ", element("span", "", answer.reason));
    panel.append(reason);
  } else if (answer.status === "confirmed" && answer.citations.some(item => item.kind === "decision")) {
    panel.append(element("p", "reason", "No reason recorded."));
  }
  const visible = new Map(snapshot.evidence.map(item => [stamp(item), item]));
  for (const source of answer.citations) {
    const item = visible.get(stamp(source));
    const attribution = element("div", "attribution");
    attribution.append(sourceButton(source, source.kind, source.value !== answer.value ? source.value : null));
    if (item?.origin) attribution.append(sourcePath(item.origin), sourceDetails(item));
    panel.append(attribution);
  }
  const past = history(answer.key);
  if (past) panel.append(past);
  return panel;
}

function selectAnswer(key) {
  selectedKey = key;
  const selected = snapshot.answers.find(answer => answer.key === key);
  const citations = new Set(selected?.citations.map(stamp));
  for (const row of messages.children) row.classList.toggle("cited", citations.has(row.dataset.source));
  for (const article of answers.querySelectorAll("article")) {
    const active = article.dataset.key === key;
    article.querySelector("button").setAttribute("aria-pressed", String(active));
    const panel = article.querySelector(".explanation");
    if (active && !panel) article.append(explanation(selected));
    if (!active) panel?.remove();
  }
}

function briefing() {
  const details = element("details", "brief");
  const heading = element("summary");
  heading.append(icon("refer"), "Conversation summary", icon("down"));
  details.append(heading);
  const list = element("ul");
  for (const point of snapshot.summary) {
    const line = element("li");
    line.append(element("span", "", point.text));
    for (const source of point.sources) {
      const jump = element("button", "brief-source", stamp(source));
      jump.title = "Show original message";
      jump.addEventListener("click", () => {
        const target = [...messages.children].find(row => row.dataset.source === stamp(source));
        target?.focus({ preventScroll: true });
        target?.scrollIntoView({ block: "center" });
      });
      line.append(jump);
    }
    list.append(line);
  }
  details.append(list, element("p", "meta", "Derived from the visible messages. Select a source to check the original wording."));
  return details;
}

function drawAnswers() {
  const { pending, failed } = snapshot;
  const warnings = [];
  if (pending) warnings.push(pending + " pending");
  if (failed) warnings.push(failed + " failed");
  if (snapshot.awaiting_transcript) warnings.push("Waiting for source");
  if (snapshot.excluded) warnings.push("Partial history");
  status.textContent = warnings.length ? warnings.join(" · ") : filtered() ? "Historical" : "Current";
  status.className = warnings.length ? "working" : "ready";
  answers.replaceChildren();
  if (snapshot.summary?.length && !warnings.length) answers.append(briefing());
  if (warnings.length) {
    const notice = snapshot.answers.length ? "Provisional view. " : "Answers are paused. ";
    answers.append(element("p", "notice", notice + (snapshot.awaiting_transcript
      ? "A turn is incomplete or its deliveries disagree. Recheck the transcript."
      : snapshot.excluded && !failed && !pending ? "Some dialogue is outside the available history."
      : pending
      ? "Updates are processing in the background."
      : "Some messages could not be processed.")));
  } else if (!snapshot.answers.length) {
    answers.append(element("p", "empty", filtered()
      ? "No answers for these dates. Choose Latest to see all available evidence."
      : "There are no supported answers in the visible conversation."));
  }
  for (const answer of snapshot.answers) {
    const article = element("article");
    article.dataset.key = answer.key;
    const button = element("button", "answer");
    button.setAttribute("aria-controls", "messages");
    const label = element("span", "topic", title(answer.key));
    label.append(icon("down"));
    const badge = element("span", "state " + answer.status, title(answer.status));
    const fallback = {
      conflict: "Conflicting accounts",
      open: "Undecided",
      suggested: "Multiple suggestions",
      reported: "Different reports",
    }[answer.status] || "No single answer";
    button.append(label, badge, element("span", "value", answer.value ?? fallback));
    button.addEventListener("click", () => selectAnswer(answer.key));
    article.append(button);
    answers.append(article);
  }
  if (!snapshot.answers.some(answer => answer.key === selectedKey)) {
    selectedKey = (snapshot.answers.find(answer => answer.status === "confirmed") || snapshot.answers[0])?.key;
  }
  selectAnswer(selectedKey);
}

function clearView() {
  snapshot = null;
  answers.replaceChildren();
  messages.replaceChildren();
  byId("add-message").disabled = true;
  status.textContent = "Loading";
  status.className = "working";
}

function showError(error) {
  clearView();
  status.textContent = "Unavailable";
  byId("error").querySelector("span").textContent = error.message;
  byId("error").hidden = false;
}

async function recall() {
  if (!project.value || writing) return;
  clearTimeout(poll);
  const current = ++generation;
  const query = { project: project.value };
  if (asOf.value) query.as_of = asOf.value;
  if (knownBy.value) query.known_by = knownBy.value;
  byId("latest").disabled = !filtered();
  byId("error").hidden = true;
  byId("workspace").setAttribute("aria-busy", "true");
  try {
    const result = await api("recall", query);
    if (current !== generation) return;
    if (result.project !== project.value) throw new Error("The project changed. Please refresh.");
    if (activeSource && !result.evidence.some(item => stamp(item) === stamp(activeSource))) {
      document.querySelector("dialog[open]")?.close();
      byId("announcement").textContent = "The source is no longer available at this revision.";
    }
    if (JSON.stringify(snapshot) !== JSON.stringify(result)) {
      snapshot = result;
      drawMessages();
      drawAnswers();
    }
    byId("add-message").disabled = result.project.startsWith("sim-");
    if (result.pending) poll = setTimeout(recall, 500);
  } catch (error) {
    if (current !== generation) return;
    if (activeSource) document.querySelector("dialog[open]")?.close();
    showError(error);
  } finally {
    if (current === generation) byId("workspace").setAttribute("aria-busy", "false");
  }
}

function chooseProject(id) {
  if (![...project.options].some(item => item.value === id)) project.add(new Option(id, id));
  project.value = id;
  const parts = id.match(/^(.+)-([0-9a-f]{8})$/);
  byId("project-title").textContent = parts ? title(parts[1]) : id;
  byId("project-id").textContent = parts ? parts[2] : "";
  project.disabled = byId("refresh").disabled = false;
  try { localStorage.setItem(projectStorage, id); } catch { /* Storage can be disabled. */ }
  selectedKey = undefined;
  asOf.value = knownBy.value = "";
  clearView();
}

function scenarioChoices(scenarios) {
  byId("choices").replaceChildren();
  for (const item of scenarios) {
    const choice = element("label", "choice");
    const input = element("input");
    input.type = "radio";
    input.name = "scenario";
    input.value = item.id;
    input.checked = item.id === "lantern";
    input.required = true;
    const copy = element("span");
    copy.append(element("strong", "", item.title), element("span", "", item.description));
    choice.append(input, copy);
    byId("choices").append(choice);
  }
}

async function start() {
  byId("error").hidden = true;
  try {
    const [{ projects }, { scenarios }] = await Promise.all([api("projects"), api("scenarios")]);
    scenarioChoices(scenarios);
    project.replaceChildren(...projects.map(id => new Option(id, id)));
    let saved;
    try { saved = localStorage.getItem(projectStorage); } catch { /* Use the default scenario. */ }
    const existing = projects.includes(saved) ? saved : projects.find(id => /^lantern(-[a-f0-9]{8})?$/.test(id));
    chooseProject(existing || (await api("demo", { scenario: "lantern" })).project);
    byId("new-scenario").disabled = false;
    await recall();
  } catch (error) {
    byId("project-title").textContent = "Unavailable";
    showError(error);
  }
}

function openDialog(id) {
  const dialog = byId(id);
  dialog.querySelector(".failure").textContent = "";
  dialog.showModal();
}

function latestDate() {
  let date = "";
  for (const item of snapshot.evidence) {
    if (item.learned_on > date) date = item.learned_on;
  }
  return date || new Date().toISOString().slice(0, 10);
}

function openEditor(item) {
  activeSource = item;
  const editing = Boolean(item);
  byId("editor-title").textContent = editing ? "Edit message" : "Add message";
  byId("editor-hint").textContent = editing
    ? "Saving creates revision " + (item.revision + 1) + " of " + item.source_id + ". The speaker and role stay the same."
    : "Use fictional dialogue only. The lab recognizes a limited set of English statements. Saving opens the latest view.";
  byId("speaker").disabled = byId("role").disabled = editing;
  byId("speaker").value = item?.speaker || "";
  byId("role").value = item?.role || "participant";
  byId("text").value = item?.text || "";
  byId("said").value = item?.said_on || latestDate();
  byId("learned").value = latestDate();
  byId("learned").min = byId("said").value;
  byId("save-message").textContent = editing ? "Save revision" : "Add message";
  openDialog("editor");
}

function onSubmit(id, operation) {
  const form = byId(id);
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (writing) return;
    clearTimeout(poll);
    generation++;
    writing = true;
    form.inert = true;
    form.setAttribute("aria-busy", "true");
    const errorMessage = form.querySelector(".failure");
    errorMessage.textContent = "";
    try {
      byId("announcement").textContent = await operation();
      form.closest("dialog").close();
      clearView();
    } catch (error) {
      errorMessage.textContent = error.message;
    } finally {
      writing = false;
      form.inert = false;
      form.setAttribute("aria-busy", "false");
      await recall();
    }
  });
}

onSubmit("scenario-form", async () => {
  const scenario = new FormData(byId("scenario-form")).get("scenario");
  const result = await api("demo", { scenario });
  chooseProject(result.project);
  return "Opened " + result.project;
});

onSubmit("message-form", async () => {
  const message = {
    project: project.value,
    source_id: activeSource?.source_id || retryCapture?.message.source_id || "m-" + crypto.randomUUID(),
    revision: (activeSource?.revision || 0) + 1,
    speaker: activeSource?.speaker ?? byId("speaker").value.trim(),
    role: activeSource?.role ?? byId("role").value,
    text: byId("text").value,
    said_on: byId("said").value,
    learned_on: byId("learned").value,
  };
  const encoder = new TextEncoder();
  if (!message.speaker || !message.text.trim()) throw new Error("Enter a speaker and a message.");
  if (encoder.encode(message.speaker).length > 80) throw new Error("Shorten the speaker name to 80 bytes or less.");
  if (encoder.encode(message.text).length > 8000) throw new Error("Shorten the message to 8,000 bytes or less.");
  if (JSON.stringify(retryCapture?.message) !== JSON.stringify(message)) {
    retryCapture = { request_id: crypto.randomUUID(), message };
  }
  await api("capture", retryCapture);
  asOf.value = knownBy.value = "";
  return "Saved " + stamp(message);
});

onSubmit("restrict-form", async () => {
  await api("revoke", { project: project.value, source_id: activeSource.source_id });
  return "Source restricted across all dates.";
});

for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => button.closest("dialog").close());
}
for (const dialog of document.querySelectorAll("dialog")) {
  dialog.addEventListener("cancel", event => { if (writing) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    activeSource = retryCapture = undefined;
    byId("message-form").reset();
    byId("restriction-description").textContent = "";
  });
}
byId("said").addEventListener("change", () => { byId("learned").min = byId("said").value; });
byId("new-scenario").addEventListener("click", () => openDialog("scenario"));
byId("explain-dates").addEventListener("click", () => byId("date-help").showModal());
byId("add-message").addEventListener("click", () => openEditor());
byId("refresh").addEventListener("click", recall);
byId("retry").addEventListener("click", () => project.disabled ? start() : recall());
project.addEventListener("change", () => {
  chooseProject(project.value);
  recall();
});
for (const input of [asOf, knownBy]) {
  input.addEventListener("change", () => {
    clearView();
    recall();
  });
}
byId("latest").addEventListener("click", () => {
  asOf.value = knownBy.value = "";
  clearView();
  recall();
});
window.addEventListener("focus", () => { if (!project.disabled) recall(); });
start();
