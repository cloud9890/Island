// A job only advances after the PC acknowledges the offset and running CRC.
const CHUNK_SIZE = 4 * 1024 * 1024;
const jobs = new Set();
let active = 0;
const crcTable = Uint32Array.from({length: 256}, (_, value) => {
  for (let i = 0; i < 8; i++) value = (value >>> 1) ^ ((value & 1) ? 0xedb88320 : 0);
  return value;
});

function checksum(previous, bytes) {
  let crc = ~previous;
  for (let i = 0; i < bytes.length; i++) crc = (crc >>> 8) ^ crcTable[(crc ^ bytes[i]) & 255];
  return (~crc) >>> 0;
}

function newId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");
}

function renderJob(job, message, progress = job.offset) {
  const {row, state, file} = job;
  const pct = state === "done" ? 100 : Math.min(99, Math.floor(progress * 100 / (file.size || 1)));
  row.dataset.state = state;
  row.querySelector("i").style.width = pct + "%";
  row.querySelector(".status").textContent = message;
  row.querySelector(".percent").textContent = pct + "%";
  const action = row.querySelector(".action");
  action.textContent = {queued:"Pause", waiting:"Pause", sending:"Pause", paused:"Resume", failed:"Retry", stale:"Restart"}[state] || "";
  action.hidden = !action.textContent;
  const cancel = row.querySelector(".cancel");
  cancel.disabled = state === "cancelling";
  cancel.textContent = state === "done" ? "Dismiss" : "Cancel";
}

function finish(job, result) {
  jobs.delete(job);
  job.state = "done";
  job.row.querySelector(".file-name").textContent = result.name || job.file.name;
  renderJob(job, "Saved to Shelf · " + fmtSize(job.file.size));
  remember(result.name || job.file.name, job.file.size, true);
  job.file = null;
  $("queue").appendChild(job.row);
  $("sentCount").textContent = ++sentTotal + " sent";
  const completed = $("queue").querySelectorAll('[data-state="done"]');
  if (completed.length > 4) completed[0].remove();
}

function removeRow(job) {
  job.row.remove();
  $("queueHeader").hidden = !$("queue").childElementCount;
}

function notifyPause(job) {
  if (!job.started) return;
  fetch("/pause?t=" + encodeURIComponent(TOKEN) + "&id=" + job.id,
    {method:"POST", body:""}).catch(() => {});
}

async function cancelJob(job) {
  if (job.state === "done") return removeRow(job);
  job.state = "cancelling";
  renderJob(job, "Cancelling…");
  // Let the outstanding request settle before asking the PC to discard it.
  if (job.busy) return;
  clearTimeout(job.timer);
  if (job.started) {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 8000);
    try {
      const response = await fetch("/cancel?t=" + encodeURIComponent(TOKEN) + "&id=" + job.id,
        {method:"POST", body:"", signal:controller.signal});
      const result = await response.json();
      if (result.done) return finish(job, result);
      if (!result.cancelled) throw new Error();
    } catch {
      toast("PC unavailable. Check the Shelf. Unfinished files expire automatically.");
    } finally {
      clearTimeout(timeout);
    }
  }
  jobs.delete(job);
  removeRow(job);
}

function sendChunk(job, bytes, crc) {
  return new Promise((resolve, reject) => {
    const request = new XMLHttpRequest();
    const params = new URLSearchParams({
      id:job.id, name:job.file.name, size:job.file.size, offset:job.offset, crc
    });
    request.open("POST", "/upload?t=" + encodeURIComponent(TOKEN) + "&" + params);
    request.timeout = 120000;
    request.responseType = "json";
    request.upload.onprogress = e => {
      if (job.state !== "sending") return;
      const progress = job.offset + e.loaded;
      const seconds = Math.max(0.1, (performance.now() - job.startTime) / 1000);
      const rate = (progress - job.startOffset) / seconds;
      const left = Math.ceil((job.file.size - progress) / rate);
      const eta = left >= 60 ? Math.ceil(left / 60) + " min" : left + "s";
      const info = progress === job.file.size ? "Saving to Shelf…" :
        fmtSize(progress) + " of " + fmtSize(job.file.size) + " · " + fmtSize(Math.round(rate)) + "/s" +
        (rate && seconds > 1 ? " · " + eta + " left" : "");
      renderJob(job, info, progress);
    };
    request.onload = () => {
      const status = request.status;
      if (status === 200 && request.response) return resolve(request.response);
      const message = status === 403 ? "QR expired. Scan the new code." :
        request.response?.error || "Transfer interrupted";
      reject(Object.assign(new Error(message), {status}));
    };
    request.onerror = request.ontimeout = () => reject(new Error("Connection lost"));
    job.started = true;
    request.send(bytes);
  });
}

async function upload(job) {
  job.busy = true;
  job.state = "sending";
  job.startTime = performance.now();
  job.startOffset = job.offset;
  renderJob(job, "Sending · " + fmtSize(job.file.size));
  try {
    while (job.state === "sending") {
      const end = Math.min(job.offset + CHUNK_SIZE, job.file.size);
      const bytes = new Uint8Array(await job.file.slice(job.offset, end).arrayBuffer());
      if (job.state !== "sending") break;
      const crc = checksum(job.crc, bytes);
      const result = await sendChunk(job, bytes, crc);
      if (result.offset !== end || result.crc !== crc || result.done !== (end === job.file.size)) {
        throw new Error("Invalid confirmation from PC");
      }
      job.offset = end;
      job.crc = crc;
      job.failures = 0;
      if (result.done) return finish(job, result);
    }
  } catch (error) {
    if (job.state !== "sending") return;
    const retryable = [undefined, 0, 408, 422, 429, 500, 503].includes(error.status);
    if (retryable && job.failures < 4) {
      const delay = 2 ** job.failures++;
      job.state = "waiting";
      renderJob(job, error.message + " · Retrying in " + delay + "s");
      job.timer = setTimeout(() => {
        job.state = "queued";
        renderJob(job, "Queued");
        pump();
      }, delay * 1000);
    } else {
      job.state = error.status === 409 ? "stale" : "failed";
      renderJob(job, error.message);
    }
  } finally {
    job.busy = false;
    active--;
    if (job.state === "pausing") {
      job.state = "paused";
      notifyPause(job);
      renderJob(job, "Paused · " + fmtSize(job.offset) + " sent");
    }
    if (job.state === "cancelling") cancelJob(job);
    pump();
  }
}

function pump() {
  for (const job of jobs) {
    if (active >= 2) break;
    if (job.state !== "queued") continue;
    active++;
    upload(job);
  }
}

$("picker").addEventListener("change", event => {
  for (const file of event.target.files) {
    if (file.size > 32 * 1024 ** 3) {
      toast("Over the 32 GiB limit · " + file.name);
      continue;
    }
    const row = $("uploadRow").content.firstElementChild.cloneNode(true);
    const job = {id:newId(), file, row, offset:0, crc:0, failures:0, state:"queued"};
    row.querySelector(".file-name").textContent = file.name;
    row.querySelector(".action").onclick = () => {
      if (job.state === "queued" || job.state === "sending" || job.state === "waiting") {
        clearTimeout(job.timer);
        job.state = job.busy ? "pausing" : "paused";
        if (!job.busy) notifyPause(job);
        renderJob(job, job.busy ? "Pausing after this chunk…" : "Paused");
      } else {
        if (job.state === "stale") Object.assign(job, {id:newId(), offset:0, crc:0, started:false});
        job.failures = 0;
        job.state = "queued";
        renderJob(job, "Queued");
        pump();
      }
    };
    row.querySelector(".cancel").onclick = () => cancelJob(job);
    $("queueHeader").hidden = false;
    $("queue").insertBefore(row, $("queue").querySelector('[data-state="done"]'));
    jobs.add(job);
    renderJob(job, "Queued · " + fmtSize(file.size));
  }
  event.target.value = "";
  pump();
});
