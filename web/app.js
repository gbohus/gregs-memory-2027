const byId = id => document.getElementById(id);
const project = byId("project");
const asOf = byId("as-of");
const knownBy = byId("known-by");
const messages = byId("messages");
const answers = byId("answers");
const status = byId("status");
const trace = byId("trace");
const traceQuery = byId("trace-query");
const traceStatus = byId("trace-status");
const traceResults = byId("trace-results");
const tracePages = byId("trace-pages");
const retentionStatus = byId("retention-status");
const allWork = "All work";
const dateFormat = new Intl.DateTimeFormat("en-US", {
  month: "short", day: "numeric", year: "numeric", timeZone: "UTC",
});
const formatDate = iso => dateFormat.format(new Date(iso + "T00:00:00Z"));
const title = value => value.replace(/^default\.language\./, "Default language for ")
  .replace(/[_.-]/g, " ").replace(/^./, x => x.toUpperCase());
const stamp = source => source.source_id + " · v" + source.revision;
const filtered = () => Boolean(asOf.value || knownBy.value);
const canRestore = item => item.dormant && !item.reverted;

let snapshot, selectedKey, activeSource, poll, retryCapture;
let generation = 0;
let traceGeneration = 0;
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
  if (origin.account_id) field("Account", origin.account_id);
  if (origin.actor_id) field("Author ID", origin.actor_id);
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
    if (item.learned_on) field("Learned on", formatDate(item.learned_on));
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
    if (project.value) metadata.append(element("bdi", "app-name", origin.app));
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

function historyButton(label, item, handler) {
  const button = element("button", "history-link", label);
  button.type = "button";
  button.setAttribute("aria-label", label + " · " + item.project + " · " + stamp(item));
  button.addEventListener("click", handler);
  return button;
}

function clearTrace() {
  traceGeneration++;
  traceResults.replaceChildren();
  tracePages.replaceChildren();
  traceStatus.textContent = "";
}

function traceSource(scope, source) {
  if (!Number.isSafeInteger(source.revision) || source.revision < 1) {
    clearTrace();
    traceStatus.textContent = "The linked source has no valid revision.";
    return;
  }
  return searchHistory({ project: scope, source_id: source.source_id, revision: source.revision });
}

function traceRow(item, offerRevisions) {
  const row = element("li", "trace-match");
  const heading = element("div", "meta");
  heading.append(element("strong", "", item.project), reference(item),
    element("span", "", item.speaker + " · " + title(item.role) + " · " + formatDate(item.said_on)));
  if (item.reverted) heading.append(element("strong", "state", "Edited out · history only"));
  else if (item.dormant) heading.append(element("strong", "state", "Dormant · history only"));
  row.append(heading, element("p", "utterance", item.text));
  if (item.origin) row.append(sourcePath(item.origin), sourceDetails(item));
  for (const [links, direction, label] of [
    [item.superseded_by, "to", "Replaced by"], [item.supersedes, "from", "Replaces"],
  ]) {
    for (const link of links || []) {
      const target = link[direction];
      const line = element("div", "history-actions");
      line.append(element("span", "", title(link.key) + " · " + title(link.reason) +
        (link.effective_on ? " · Effective " + formatDate(link.effective_on) : "")),
        historyButton(label + " " + stamp(target), item, () => traceSource(item.project, target)));
      row.append(line);
    }
  }
  if (item.incomplete) row.append(element("p", "state", "Partial history. Recheck before relying on this answer."));
  for (const answer of item.current) {
    row.append(element("p", "current-answer", "Current answer · " + title(answer.key) + " · " + title(answer.status) +
      (answer.value ? " · " + answer.value : "")));
  }
  const controls = element("div", "history-actions");
  if (offerRevisions) {
    controls.append(historyButton("All revisions", item, () =>
      searchHistory({ project: item.project, source_id: item.source_id })));
  }
  if (!project.value) {
    controls.append(historyButton(canRestore(item) ? "Inspect to restore" : "Inspect project", item, async () => {
      await inspect(item.project);
      if (snapshot?.project === item.project) await traceSource(item.project, item);
    }));
  } else if (canRestore(item)) {
    controls.append(historyButton("Restore", item, () => setDormant(item, false)),
      element("span", "meta", (item.project.startsWith("sim-") ? "Restore both sides of this turn." : "Restore this source.") +
        " Later decisions still apply."));
  }
  if (controls.childElementCount) row.append(controls);
  return row;
}

// Store only cursors. Going back must recheck access, even on a previously viewed page.
async function searchHistory(request, cursors = []) {
  if (writing || project.disabled || (project.value && project.value !== request.project)) return;
  clearTrace();
  trace.open = true;
  const current = traceGeneration;
  const cursor = cursors.at(-1);
  function pageButton(label, trail) {
    const button = element("button", "outline", label);
    button.type = "button";
    button.setAttribute("aria-controls", "trace-results");
    button.addEventListener("click", () => {
      if (current === traceGeneration) return searchHistory(request, trail);
    });
    tracePages.append(button);
  }
  traceStatus.textContent = "Searching history…";
  traceStatus.focus();
  try {
    const result = await api("trace", cursor ? { ...request, cursor } : request);
    if (current !== traceGeneration || !trace.open) return;
    if (result.matches.some(item => (request.project && item.project !== request.project) ||
      (request.source_id && item.source_id !== request.source_id) ||
      (request.revision && item.revision !== request.revision))) {
      throw new Error("The source changed. Search again.");
    }
    const offerRevisions = !request.source_id || Boolean(request.revision);
    const rows = result.matches.map(item => traceRow(item, offerRevisions));
    const count = rows.length;
    const next = result.next_cursor;
    const canAdvance = result.more && typeof next === "string" && next && !cursors.includes(next);
    const description = count ? count + (count === 1 ? " result" : " results") +
      " in " + (request.project || allWork) + (request.source_id ? " · " + request.source_id : "") +
      (request.revision ? " · v" + request.revision : "") : "No visible matches";
    traceStatus.textContent = description +
      (cursor || canAdvance ? " · Page " + (cursors.length + 1) : "") +
      (result.more && !canAdvance ? ". Partial results. Narrow your search." : "");
    traceResults.append(...rows);
    if (cursor) pageButton("Previous page", cursors.slice(0, -1));
    if (canAdvance) pageButton("Next page", [...cursors, next]);
    if (request.revision && count) {
      rows[0].tabIndex = -1;
      rows[0].focus();
    }
  } catch (error) {
    if (current !== traceGeneration) return;
    traceStatus.textContent = error.message;
    if (cursor) pageButton("Restart search", []);
  }
}

async function setDormant(item, dormant) {
  if (writing || !project.value || project.value !== item.project || snapshot?.project !== item.project) return;
  if (dormant ? filtered() || !snapshot.evidence.some(source => stamp(source) === stamp(item)) : !canRestore(item)) return;
  writing = true;
  byId("workspace").inert = trace.inert = byId("new-scenario").disabled = true;
  clearTimeout(poll);
  generation++;
  clearTrace();
  retentionStatus.textContent = "Updating recall…";
  try {
    const result = await api(dormant ? "forget" : "restore", { project: item.project, source_id: item.source_id });
    if (project.value !== item.project) return;
    retentionStatus.textContent = result.changed === false ? "No change needed." : dormant
      ? "Kept in history and hidden from recall." : "Restored to recall. Later decisions still apply.";
    if (dormant) retentionStatus.append(historyButton("Show in history", item, () => traceSource(item.project, item)));
  } catch (error) {
    if (project.value === item.project) retentionStatus.textContent = error.message;
  } finally {
    writing = false;
    byId("workspace").inert = trace.inert = byId("new-scenario").disabled = false;
    clearView();
    if (project.value === item.project) retentionStatus.focus();
    await recall();
  }
}

function drawMessages(view, rows) {
  if (!view.evidence.length) {
    rows.append(element("li", "empty", view.pending
      ? "Processing the conversation…"
      : filtered() ? "No visible messages for these dates." : "No messages are visible in this project."));
  }
  for (const item of view.evidence) {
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
    if (!item.claims.length && !view.pending) {
      dates.append(element("span", "", "No recognized claim"));
    }
    body.append(name, element("p", "utterance", item.text));
    if (!project.value && item.origin) body.append(sourcePath(item.origin));
    body.append(item.origin ? sourceDetails(item, dates) : dates);
    row.append(avatar, body);
    rows.append(row);
    if (!project.value) continue;
    const tools = element("div", "tools");
    const edit = action("edit", "Edit message " + stamp(item), () => openEditor(item));
    const fromIntake = view.project.startsWith("sim-");
    edit.disabled = fromIntake || filtered() || view.pending > 0;
    if (edit.disabled) edit.title = fromIntake ? "Use the original synthetic stream to make changes"
      : filtered() ? "Choose Latest to edit" : "Waiting for the latest revision";
    tools.append(edit, action("restrict", "Permanently remove access to " + item.source_id, () => {
      activeSource = item;
      byId("restriction-description").textContent =
        "Remove access to " + item.speaker + "’s message " + item.source_id + " in " + item.project + "?";
      openDialog("restriction");
    }));
    row.append(tools);
    // Only offer Forget when this source can also be found through history.
    if (!item.claims.length || item.claims.some(claim => claim.kind !== "inference")) {
      const controls = element("div", "history-actions");
      controls.append(historyButton("History", item, () => traceSource(item.project, item)));
      if (!filtered()) {
        controls.append(historyButton("Forget", item, () => setDormant(item, true)));
        controls.append(element("span", "meta", view.project.startsWith("sim-")
          ? "Keep both sides of this turn in history only." : "Keep in history only."));
      }
      body.append(controls);
    }
  }
}

// A source ID and revision identify a message only within one scope.
function jumpToSource(rows, source) {
  const row = [...rows.children].find(node => node.dataset.source === stamp(source));
  row?.focus({ preventScroll: true });
  row?.scrollIntoView({ block: "center" });
}

function sourceButton(source, kind, value, rows = messages) {
  const label = "Show " + source.speaker + "’s " + kind + " in " + stamp(source);
  const button = action("refer", label, () => jumpToSource(rows, source));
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

function appendCitations(panel, answer, visible, rows) {
  for (const source of answer.citations) {
    const item = visible.get(stamp(source));
    const attribution = element("div", "attribution");
    attribution.append(sourceButton(source, source.kind, source.value !== answer.value ? source.value : null, rows));
    if (item?.origin) {
      attribution.append(sourcePath(item.origin));
      if (project.value) attribution.append(sourceDetails(item));
    }
    panel.append(attribution);
  }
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
  appendCitations(panel, answer, visible, messages);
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

function briefing(view, rows) {
  const details = element("details", "brief");
  const heading = element("summary");
  heading.append(icon("refer"), "Conversation summary", icon("down"));
  details.append(heading);
  const list = element("ul");
  for (const point of view.summary) {
    const line = element("li");
    line.append(element("span", "", point.text));
    for (const source of point.sources) {
      const jump = element("button", "brief-source", stamp(source));
      jump.title = "Show original message";
      jump.addEventListener("click", () => jumpToSource(rows, source));
      line.append(jump);
    }
    list.append(line);
  }
  details.append(list, element("p", "meta", "Derived from the visible messages. Select a source to check the original wording."));
  return details;
}

function drawAnswers(view, list, rows) {
  const { pending, failed } = view;
  const warnings = [];
  if (pending) warnings.push(pending + " pending");
  if (failed) warnings.push(failed + " failed");
  if (view.awaiting_transcript) warnings.push("Waiting for source");
  if (view.excluded) warnings.push("Partial history");
  if (view.summary?.length && !warnings.length) list.append(briefing(view, rows));
  if (warnings.length) {
    const detail = project.value ? "" : warnings.join(" · ") + ". ";
    const notice = view.answers.length ? "Provisional view. " : "Answers are paused. ";
    list.append(element("p", "notice", detail + notice + (view.awaiting_transcript
      ? "The transcript may have changed, be incomplete or contain conflicting deliveries. Refresh to recheck."
      : view.excluded && !failed && !pending ? "Some dialogue is outside the available history."
      : pending
      ? "Updates are processing in the background."
      : "Some messages could not be processed.")));
  } else if (!view.answers.length && !view.superseded_keys?.length) {
    list.append(element("p", "empty", filtered()
      ? "No answers for these dates. Choose Latest to see all available evidence."
      : "There are no supported answers in the visible conversation."));
  }
  if (view.superseded_keys?.length) {
    list.append(element("p", "notice", "Earlier choices no longer apply to " +
      view.superseded_keys.map(title).join(", ") + ". No replacement is visible."));
  }
  const visible = project.value ? null : new Map(view.evidence.map(item => [stamp(item), item]));
  for (const answer of view.answers) {
    const article = element("article");
    article.dataset.key = answer.key;
    const button = element("button", "answer");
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
    article.append(button);
    if (project.value) {
      button.setAttribute("aria-controls", "messages");
      button.addEventListener("click", () => selectAnswer(answer.key));
    } else {
      button.title = "Inspect in " + view.project;
      button.addEventListener("click", () => inspect(view.project, answer.key));
      appendCitations(article, answer, visible, rows);
    }
    list.append(article);
  }
  if (project.value) {
    if (!view.answers.some(answer => answer.key === selectedKey)) {
      selectedKey = (view.answers.find(answer => answer.status === "confirmed") || view.answers[0])?.key;
    }
    selectAnswer(selectedKey);
  }
  return warnings.join(" · ");
}

function groupHeading(id) {
  const heading = element("h3", "scope-heading");
  const button = element("button", "outline", "Inspect");
  button.setAttribute("aria-label", "Inspect " + id);
  button.addEventListener("click", () => inspect(id));
  heading.append(element("bdi", "", id), button);
  return heading;
}

function drawWorkspace() {
  messages.replaceChildren();
  answers.replaceChildren();
  let warning = "";
  if (project.value) {
    drawMessages(snapshot, messages);
    warning = drawAnswers(snapshot, answers, messages);
  } else {
    if (!filtered()) {
      project.replaceChildren(new Option(allWork, ""), ...snapshot.projects.map(view => new Option(view.project, view.project)));
    }
    for (const view of snapshot.projects) {
      const group = element("li", "scope");
      const rows = element("ol");
      group.append(groupHeading(view.project), rows);
      messages.append(group);
      drawMessages(view, rows);
      const list = element("section", "scope");
      list.append(groupHeading(view.project));
      answers.append(list);
      if (drawAnswers(view, list, rows)) warning = "Gaps in history";
    }
    if (!snapshot.projects.length) {
      messages.append(element("li", "empty", filtered()
        ? "No visible messages for these dates." : "Choose New scenario to add a fictional conversation."));
      answers.append(element("p", "empty", "No visible decisions."));
    }
  }
  status.textContent = warning || (filtered() ? "Historical" : "Current");
  status.className = warning ? "working" : "ready";
}

function clearView() {
  clearTrace();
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

// Catch a transcript change before the watcher queues work. A stalled file
// or worker must not leave the tab polling forever. Refresh starts over.
const retryDelays = [500, 500, 1000, 2000, 4000, 8000];
const waiting = view => view.awaiting_transcript || view.pending > 0;

async function recall(attempt = 0) {
  if (project.disabled || writing) return;
  clearTimeout(poll);
  const current = ++generation;
  function retry() {
    if (attempt < retryDelays.length) {
      poll = setTimeout(() => recall(attempt + 1), retryDelays[attempt]);
    }
  }
  // A changed snapshot replaces the rows and clears the history results.
  // Check again after the request in case someone started inspecting them.
  const busy = () => attempt > 0 && ((trace.open && traceStatus.textContent) || document.querySelector("dialog[open]") ||
    messages.contains(document.activeElement) || answers.contains(document.activeElement));
  if (busy()) return retry();
  const query = project.value ? { project: project.value } : {};
  if (asOf.value) query.as_of = asOf.value;
  if (knownBy.value) query.known_by = knownBy.value;
  byId("latest").disabled = !filtered();
  byId("error").hidden = true;
  byId("workspace").setAttribute("aria-busy", "true");
  try {
    const result = await api("recall", query);
    if (current !== generation) return;
    if (busy()) return retry();
    const matches = project.value ? result.project === project.value
      : result.scope === "all" && Array.isArray(result.projects);
    if (!matches) {
      throw new Error("The project changed. Please refresh.");
    }
    if (activeSource && !result.evidence?.some(item => item.project === activeSource.project && stamp(item) === stamp(activeSource))) {
      document.querySelector("dialog[open]")?.close();
      byId("announcement").textContent = "The source is no longer available at this revision.";
    }
    if (JSON.stringify(snapshot) !== JSON.stringify(result)) {
      if (snapshot) clearTrace();
      snapshot = result;
      drawWorkspace();
    }
    byId("add-message").disabled = !project.value || project.value.startsWith("sim-");
    if (project.value ? waiting(result) : result.projects.some(waiting)) retry();
  } catch (error) {
    if (current !== generation) return;
    if (busy()) return retry();
    if (activeSource) document.querySelector("dialog[open]")?.close();
    showError(error);
  } finally {
    if (current === generation) byId("workspace").setAttribute("aria-busy", "false");
  }
}

function chooseProject(id) {
  retentionStatus.textContent = traceQuery.value = "";
  trace.open = false;
  if (![...project.options].some(item => item.value === id)) project.add(new Option(id, id));
  project.value = id;
  const parts = id.match(/^(.+)-([0-9a-f]{8})$/);
  byId("project-title").textContent = parts ? title(parts[1]) : id || allWork;
  byId("project-id").textContent = id ? parts?.[2] || "" : "Read only";
  byId("conversation-label").textContent = id ? "Conversation" : "Conversations";
  byId("scope-note").hidden = Boolean(id);
  byId("add-message").hidden = !id;
  project.disabled = byId("refresh").disabled = false;
  selectedKey = undefined;
  clearView();
}

function inspect(id, key) {
  chooseProject(id);
  selectedKey = key;
  project.focus();
  return recall();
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
    const { scenarios } = await api("scenarios");
    scenarioChoices(scenarios);
    project.replaceChildren(new Option(allWork, ""));
    chooseProject("");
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
  if (!project.value || snapshot?.project !== project.value || (item && item.project !== project.value)) return;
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
    clearTrace();
    retentionStatus.textContent = "";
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
  asOf.value = knownBy.value = "";
  chooseProject(result.project);
  return "Opened " + result.project;
});

onSubmit("message-form", async () => {
  if (!project.value || snapshot?.project !== project.value || (activeSource && activeSource.project !== project.value)) {
    throw new Error("Inspect the original project before editing.");
  }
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
  if (!project.value || activeSource?.project !== project.value) throw new Error("Inspect the original project first.");
  await api("revoke", { project: project.value, source_id: activeSource.source_id });
  return "Access removed permanently from recall and history.";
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
byId("trace-form").addEventListener("submit", event => {
  event.preventDefault();
  const query = traceQuery.value.trim();
  const size = new TextEncoder().encode(query).length;
  if (size < 3 || size > 256 || /\p{Cc}/u.test(query)) {
    clearTrace();
    traceStatus.textContent = "Enter 3 to 256 bytes of text without control characters.";
    return;
  }
  return searchHistory(project.value ? { project: project.value, query } : { query });
});
byId("trace-clear").addEventListener("click", () => {
  clearTrace();
  traceQuery.value = "";
  traceQuery.focus();
});
traceQuery.addEventListener("input", clearTrace);
trace.addEventListener("toggle", () => {
  if (!trace.open) {
    clearTrace();
    traceQuery.value = "";
  }
});
function refresh() {
  clearTrace();
  retentionStatus.textContent = "";
  return recall();
}
byId("refresh").addEventListener("click", refresh);
byId("retry").addEventListener("click", () => project.disabled ? start() : recall());
project.addEventListener("change", () => inspect(project.value));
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
window.addEventListener("focus", () => { if (!project.disabled) refresh(); });
start();
