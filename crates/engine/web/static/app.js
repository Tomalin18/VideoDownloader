"use strict";

const form = document.querySelector("#submit");
const submit = form.querySelector('button[type="submit"]');
const input = document.querySelector("#urls");
const feedback = document.querySelector("#feedback");
const list = document.querySelector("#jobs");
const empty = document.querySelector("#empty");
const library = document.querySelector("#library");
const libraryEmpty = document.querySelector("#library-empty");
const categoryEmpty = document.querySelector("#category-empty");
const folders = document.querySelector("#folders");
const folderNav = document.querySelector("#folder-nav");
const folderTitle = document.querySelector("#folder-title");
const backCategory = document.querySelector("#back-category");
const saveFolder = document.querySelector("#save-folder");
const newFolder = document.querySelector("#new-folder");
const folderDialog = document.querySelector("#folder-dialog");
const createFolder = document.querySelector("#create-folder");
const folderName = document.querySelector("#folder-name");
const folderCategory = document.querySelector("#folder-category");
const folderFeedback = document.querySelector("#folder-feedback");
const template = document.querySelector("#job-template");
const rows = new Map();
let labels;
let requestVersion = 0;
let submitting = false;
let latest = {jobs: [], folders: []};
let folderSignature = "";
let selectionSignature = "";
const orderTitles = new Intl.Collator(document.documentElement.lang, {numeric: true});
const megabytes = new Intl.NumberFormat(document.documentElement.lang, {
  style: "unit", unit: "megabyte", maximumFractionDigits: 1
});

async function api(path, body) {
  const options = body === undefined ? {} : {
    method: "POST",
    headers: {"Content-Type": "application/json"},
    body: JSON.stringify(body)
  };
  const response = await fetch(path, options);
  const result = await response.json();
  if (response.status === 401) location.replace("/pair");
  if (!response.ok) throw new Error(result.error ?? "connection");
  return result;
}

function jobButton(job, action, label) {
  const button = document.createElement("button");
  button.textContent = labels[label];
  if (action === "remove") button.className = "remove-job";
  button.addEventListener("click", async () => {
    const buttons = button.parentElement.querySelectorAll("button");
    buttons.forEach(item => { item.disabled = true; });
    try {
      await api(`/api/jobs/${job.id}/${action}`, {});
      if (action === "remove") rows.get(job.id)?.remove();
      feedback.textContent = "";
      await refresh();
    } catch (error) {
      feedback.textContent = labels[error.message] ?? labels.connection;
    } finally {
      buttons.forEach(item => { item.disabled = false; });
    }
  });
  return button;
}

function updateJob(job) {
  let row = rows.get(job.id);
  if (!row) {
    row = template.content.firstElementChild.cloneNode(true);
    rows.set(job.id, row);
  }
  row.querySelector(".host").textContent = job.host;
  row.querySelector(".host").hidden = !job.host;
  row.querySelector("h3").textContent = job.title;
  const error = row.querySelector(".error");
  error.hidden = !job.error;
  error.textContent = labels[job.error] ?? "";
  const progress = row.querySelector("progress");
  progress.hidden = job.status !== "running";
  const current = job.progress;
  if (current?.percent == null) progress.removeAttribute("value");
  else progress.value = current.percent;
  let status = labels.status[job.status];
  if (job.status === "running" && current) {
    if (current.percent === null) status = labels.progress_size.replace("{size}", megabytes.format(current.bytes / 1e6));
    else status = labels[current.estimated ? "progress_estimate" : "progress_exact"].replace("{percent}", current.percent);
  }
  row.querySelector(".status").textContent = status;
  if (row.dataset.status === job.status) return row;

  row.dataset.status = job.status;
  const actions = row.querySelector(".actions");
  actions.replaceChildren();
  if (job.status === "done") {
    job.files.forEach((filename, index) => {
      if (job.playable?.[index]) {
        const play = document.createElement("a");
        play.href = `/watch/${job.id}/${index}`;
        play.textContent = job.files.length === 1 ? labels.watch : `${labels.watch} ${index + 1}`;
        play.className = "file-link watch-link";
        actions.append(play);
      }
      const link = document.createElement("a");
      link.href = `/files/${job.id}/${index}`;
      link.textContent = job.files.length === 1 ? labels.save : `${labels.save} ${index + 1}`;
      link.className = "file-link";
      link.download = filename;
      actions.append(link);
    });
  } else {
    if (["queued", "running"].includes(job.status)) actions.append(jobButton(job, "cancel", "stop"));
    if (["canceled", "failed"].includes(job.status)) actions.append(jobButton(job, "retry", "retry"));
    if (job.status !== "saving") actions.append(jobButton(job, "remove", "remove"));
  }
  return row;
}

function renderRows(target, jobs) {
  const ids = new Set(jobs.map(job => job.id));
  for (const child of [...target.children]) {
    if (!ids.has(child.dataset.jobId)) child.remove();
  }
  jobs.forEach((job, index) => {
    const row = updateJob(job);
    row.dataset.jobId = job.id;
    if (target.children[index] !== row) target.insertBefore(row, target.children[index] ?? null);
  });
}

function openFolder(name) {
  const url = new URL(location.href);
  if (name) url.searchParams.set("folder", name);
  else url.searchParams.delete("folder");
  history.pushState({}, "", url);
  renderFolders();
  if (name) folderTitle.focus();
  else folders.querySelector("button")?.focus();
}

function categoryFor(path) {
  const [category] = (path ?? "").split("/");
  return Object.values(labels.categories).includes(category) ? category : labels.categories.video;
}

function folderLabel(path) {
  return path.split("/").at(-1);
}

function renderFolders() {
  const byFolder = new Map(latest.folders.map(name => [name, []]));
  const assets = new Set();
  for (const job of latest.jobs) {
    if (job.status !== "done" || (job.asset && assets.has(job.asset))) continue;
    if (job.asset) assets.add(job.asset);
    byFolder.get(job.folder)?.push(job);
  }
  const current = new URL(location.href).searchParams.get("folder");
  const categories = Object.values(labels.categories);
  const selected = byFolder.get(current) ?? byFolder.get(`${labels.categories.video}/${current}`);
  const category = categories.includes(current) || selected ? categoryFor(current) : null;
  folderNav.hidden = !category;
  folders.hidden = Boolean(selected);
  library.hidden = !selected;
  libraryEmpty.hidden = !selected || selected.length > 0;
  backCategory.hidden = !selected;
  backCategory.textContent = category ?? "";
  folderTitle.textContent = selected ? folderLabel(current) : category ?? "";
  categoryEmpty.hidden = true;
  if (selected) {
    renderRows(library, selected.sort((a, b) => orderTitles.compare(a.title, b.title)));
    return;
  }
  const cards = category
    ? [...byFolder].filter(([path]) => categoryFor(path) === category).map(([path, jobs]) => [path, jobs.length])
    : categories.map(name => [name, [...byFolder.keys()].filter(path => categoryFor(path) === name).length]);
  categoryEmpty.hidden = !category || cards.length > 0;
  const signature = JSON.stringify([category, cards]);
  if (signature === folderSignature) return;
  folderSignature = signature;
  folders.replaceChildren();
  for (const [name, total] of cards) {
    const card = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.addEventListener("click", () => openFolder(name));
    const icon = document.createElement("span");
    icon.className = "folder-symbol";
    icon.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.className = "folder-label";
    text.textContent = folderLabel(name);
    const count = document.createElement("small");
    count.textContent = labels[category ? "count" : "folder_count"].replace("{count}", total);
    text.append(count);
    button.append(icon, text);
    card.append(button);
    folders.append(card);
  }
}

async function refresh() {
  const version = ++requestVersion;
  try {
    const data = await api("/api/jobs");
    if (version !== requestVersion) return;
    const {jobs, folders: names, disk} = data;
    latest = data;
    if (!disk) feedback.textContent = labels.disk;
    else if ([labels.disk, labels.connection].includes(feedback.textContent)) feedback.textContent = "";
    submit.disabled = !disk || submitting;
    saveFolder.disabled = !disk;
    newFolder.disabled = !disk;
    const signature = JSON.stringify(names);
    if (signature !== selectionSignature) {
      selectionSignature = signature;
      const previous = saveFolder.value;
      const groups = Object.values(labels.categories).map(category => {
        const group = document.createElement("optgroup");
        group.label = category;
        group.append(...names.filter(name => categoryFor(name) === category).map(name => new Option(folderLabel(name), name)));
        return group;
      }).filter(group => group.children.length > 0);
      saveFolder.replaceChildren(...groups);
      saveFolder.value = names.includes(previous) ? previous : `${labels.categories.video}/${labels.unfiled}`;
    }
    const transfers = jobs.filter(job => job.status !== "done");
    empty.hidden = transfers.length > 0;
    const visible = new Set(jobs.map(job => job.id));
    for (const [id, row] of rows) {
      if (!visible.has(id)) {
        row.remove();
        rows.delete(id);
      }
    }
    renderRows(list, transfers);
    renderFolders();
  } catch {
    if (version !== requestVersion) return;
    feedback.textContent = labels.connection;
    submit.disabled = true;
    saveFolder.disabled = true;
    newFolder.disabled = true;
  }
}

form.addEventListener("submit", async event => {
  event.preventDefault();
  if (!labels || submitting || !input.value.trim()) return;
  submitting = true;
  submit.disabled = true;
  try {
    await api("/api/jobs", {urls: input.value, folder: saveFolder.value});
    input.value = "";
    feedback.textContent = "";
  } catch (error) {
    feedback.textContent = labels[error.message] ?? labels.connection;
  } finally {
    submitting = false;
    await refresh();
  }
});

document.querySelector("#back-folders").addEventListener("click", () => openFolder(null));
backCategory.addEventListener("click", () => openFolder(categoryFor(new URL(location.href).searchParams.get("folder"))));
window.addEventListener("popstate", () => { if (labels) renderFolders(); });
newFolder.addEventListener("click", () => {
  folderName.value = "";
  folderFeedback.textContent = "";
  folderCategory.value = categoryFor(new URL(location.href).searchParams.get("folder") ?? saveFolder.value);
  folderDialog.showModal();
});
document.querySelector("#close-folder").addEventListener("click", () => folderDialog.close());
createFolder.addEventListener("submit", async event => {
  event.preventDefault();
  const button = createFolder.querySelector('button[type="submit"]');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const result = await api("/api/folders", {name: folderName.value, category: folderCategory.value});
    await refresh();
    saveFolder.value = result.folder;
    folderDialog.close();
  } catch (error) {
    folderFeedback.textContent = labels[error.message] ?? labels.connection;
  } finally {
    button.disabled = false;
  }
});

async function start() {
  try {
    labels = await api("/api/labels");
  } catch {
    setTimeout(start, 2500);
    return;
  }
  await refresh();
  setInterval(refresh, 2200);
}
start();
