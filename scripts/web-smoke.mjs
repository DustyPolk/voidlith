#!/usr/bin/env node
// Runs a web build in headless Chromium and says whether it drew.
//
//   node scripts/web-smoke.mjs <folder> [--frames <n>] [--screenshot <png>] [--timeout <seconds>]
//
// <folder> is what `voidlith web` or scripts/build-web.sh wrote: index.html and the rest.
// The script serves it on a local port, opens it in /usr/bin/chromium (or $CHROMIUM) with
// WebGPU on the machine's graphics card, waits for the game's first picture and then for
// <n> animation frames (300 if not given), and saves a picture of the page
// (target/web-smoke/<folder's name>.png if not given). It prints every line the page
// wrote to the console, then the graphics adapter, and one line of numbers: the
// milliseconds from opening the page to the game's first picture, and the milliseconds
// the <n> frames after it took.
//
// Exits 1 when the page wrote an error to the console, threw, failed to load a file, or
// did not draw a picture and <n> frames before the timeout (60 seconds if not given). A
// canvas of one flat colour is not a picture: Chromium's software adapter leaves the
// canvas white and reports no error.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, extname, join, resolve, sep } from "node:path";

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm", ".json": "application/json", ".png": "image/png" };

function parseArgs(argv) {
    const opts = { frames: 300, timeout: 60, screenshot: null, folder: null };
    for (let i = 0; i < argv.length; i++) {
        const value = () => {
            if (i + 1 >= argv.length) throw new Error(`${argv[i]} needs a value`);
            return argv[++i];
        };
        if (argv[i] === "--frames") opts.frames = Number(value());
        else if (argv[i] === "--timeout") opts.timeout = Number(value());
        else if (argv[i] === "--screenshot") opts.screenshot = value();
        else if (argv[i].startsWith("-")) throw new Error(`unknown option ${argv[i]}`);
        else if (opts.folder) throw new Error(`unexpected argument ${argv[i]}`);
        else opts.folder = argv[i];
    }
    if (!opts.folder) throw new Error("usage: node scripts/web-smoke.mjs <folder> [--frames <n>] [--screenshot <png>] [--timeout <seconds>]");
    if (!(opts.frames > 0) || !(opts.timeout > 0)) throw new Error("--frames and --timeout take a number above 0");
    opts.folder = resolve(opts.folder);
    opts.screenshot = resolve(opts.screenshot ?? join("target", "web-smoke", `${basename(opts.folder)}.png`));
    return opts;
}

function serve(folder) {
    const server = createServer((req, res) => {
        const path = resolve(folder, "." + decodeURIComponent(new URL(req.url, "http://localhost").pathname));
        const file = path.endsWith(sep) || path === folder ? join(path, "index.html") : path;
        try {
            if (!file.startsWith(folder + sep)) throw new Error("outside the folder");
            const body = readFileSync(file);
            res.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream" }).end(body);
        } catch {
            res.writeHead(404).end();
        }
    });
    return new Promise((done) => server.listen(0, "127.0.0.1", () => done(server)));
}

function launch(profile) {
    const browser = spawn(process.env.CHROMIUM ?? "/usr/bin/chromium", [
        "--headless=new",
        "--enable-unsafe-webgpu",
        "--enable-features=Vulkan",
        "--use-angle=vulkan",
        "--no-first-run",
        "--remote-debugging-port=0",
        `--user-data-dir=${profile}`,
        "--window-size=1280,800",
        "about:blank",
    ], { stdio: ["ignore", "ignore", "pipe"] });
    const endpoint = new Promise((found, failed) => {
        let text = "";
        browser.stderr.on("data", (chunk) => {
            text += chunk;
            const match = text.match(/DevTools listening on (ws:\/\/\S+)/);
            if (match) found(match[1]);
        });
        browser.on("error", (e) => failed(new Error(`chromium did not start: ${e.message}`)));
        browser.on("exit", (code) => failed(new Error(`chromium exited (${code}) before it could be driven`)));
    });
    return { browser, endpoint };
}

class Devtools {
    constructor(socket) {
        this.socket = socket;
        this.next = 1;
        this.waiting = new Map();
        this.listeners = [];
        socket.addEventListener("message", (event) => {
            const message = JSON.parse(event.data);
            if (message.id) {
                const { done, failed } = this.waiting.get(message.id);
                this.waiting.delete(message.id);
                message.error ? failed(new Error(message.error.message)) : done(message.result);
            } else {
                for (const listener of this.listeners) listener(message);
            }
        });
    }

    static open(url) {
        const socket = new WebSocket(url);
        return new Promise((done, failed) => {
            socket.addEventListener("open", () => done(new Devtools(socket)));
            socket.addEventListener("error", () => failed(new Error("could not reach chromium's debugging port")));
        });
    }

    send(method, params = {}, sessionId) {
        const id = this.next++;
        this.socket.send(JSON.stringify({ id, method, params, sessionId }));
        return new Promise((done, failed) => this.waiting.set(id, { done, failed }));
    }
}

function consoleText(args) {
    return args.map((a) => a.value ?? a.description ?? a.unserializableValue ?? a.type).join(" ");
}

// The canvas is read inside the animation frame only. Once the frame's task ends, the
// browser swaps a WebGPU canvas's drawing buffer for a cleared one, and a read after that
// can see one flat colour.
const FRAME_COUNTER = `(frames) => new Promise((done) => {
    let first = null, count = 0;
    const colours = (canvas) => {
        const copy = document.createElement("canvas");
        copy.width = 64;
        copy.height = 64;
        const ctx = copy.getContext("2d");
        ctx.drawImage(canvas, 0, 0, 64, 64);
        const seen = new Set();
        const data = ctx.getImageData(0, 0, 64, 64).data;
        for (let i = 0; i < data.length; i += 4) seen.add(data[i] << 16 | data[i + 1] << 8 | data[i + 2]);
        return seen.size;
    };
    const step = async (now) => {
        const canvas = document.querySelector("canvas");
        if (first !== null) count += 1;
        else if (canvas && canvas.width > 0 && colours(canvas) > 1) first = now;
        if (count < frames) return requestAnimationFrame(step);
        const lastColours = colours(canvas);
        const info = (await navigator.gpu?.requestAdapter())?.info;
        done(JSON.stringify({ first, last: now, colours: lastColours, adapter: info ? info.vendor + " " + info.architecture : "none" }));
    };
    requestAnimationFrame(step);
})`;

async function run(opts) {
    const server = await serve(opts.folder);
    const profile = mkdtempSync(join(tmpdir(), "web-smoke-"));
    const { browser, endpoint } = launch(profile);
    const lines = [];
    const errors = [];
    try {
        const devtools = await Devtools.open(await endpoint);
        const { targetId } = await devtools.send("Target.createTarget", { url: "about:blank" });
        const { sessionId } = await devtools.send("Target.attachToTarget", { targetId, flatten: true });
        const page = (method, params) => devtools.send(method, params, sessionId);
        devtools.listeners.push(({ method, params }) => {
            if (method === "Runtime.consoleAPICalled") {
                const text = consoleText(params.args);
                lines.push(`[${params.type}] ${text}`);
                if (params.type === "error" || params.type === "assert") errors.push(text);
            } else if (method === "Runtime.exceptionThrown") {
                const text = params.exceptionDetails.exception?.description ?? params.exceptionDetails.text;
                lines.push(`[exception] ${text}`);
                errors.push(text);
            } else if (method === "Log.entryAdded" && params.entry.level === "error") {
                const text = `${params.entry.text} ${params.entry.url ?? ""}`.trim();
                lines.push(`[browser] ${text}`);
                errors.push(text);
            }
        });
        await page("Runtime.enable");
        await page("Log.enable");
        await page("Page.enable");
        await page("Page.addScriptToEvaluateOnNewDocument", { source: `window.webSmoke = (${FRAME_COUNTER})(${opts.frames});` });
        const loaded = new Promise((done) => devtools.listeners.push(({ method }) => method === "Page.loadEventFired" && done()));
        await page("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/` });

        const counted = loaded.then(() => page("Runtime.evaluate", { expression: "window.webSmoke", awaitPromise: true, returnByValue: true }));
        let timer;
        const timedOut = new Promise((done) => (timer = setTimeout(() => done(null), opts.timeout * 1000)));
        const result = await Promise.race([counted, timedOut]);
        clearTimeout(timer);
        let timing = null;
        if (result === null) {
            errors.push(`the game did not draw a picture and ${opts.frames} more frames within ${opts.timeout} seconds`);
        } else if (result.exceptionDetails) {
            errors.push(`the frame counter failed: ${result.exceptionDetails.text}`);
        } else {
            timing = JSON.parse(result.result.value);
        }

        const shot = await page("Page.captureScreenshot", { format: "png" });
        mkdirSync(dirname(opts.screenshot), { recursive: true });
        writeFileSync(opts.screenshot, Buffer.from(shot.data, "base64"));
        return { lines, errors, timing };
    } finally {
        browser.kill();
        server.close();
        await new Promise((done) => browser.on("exit", done));
        rmSync(profile, { recursive: true, force: true });
    }
}

let opts;
try {
    opts = parseArgs(process.argv.slice(2));
} catch (e) {
    console.error(`web-smoke: ${e.message}`);
    process.exit(2);
}
try {
    const { lines, errors, timing } = await run(opts);
    for (const line of lines) console.log(line);
    if (timing) {
        console.log(`web-smoke: WebGPU adapter ${timing.adapter}, ${timing.colours} colours in the last frame`);
        console.log(`web-smoke: first picture at ${timing.first.toFixed(0)} ms, ${opts.frames} frames in ${(timing.last - timing.first).toFixed(0)} ms (${((timing.last - timing.first) / opts.frames).toFixed(2)} ms a frame)`);
    }
    console.log(`web-smoke: screenshot ${opts.screenshot}`);
    if (errors.length > 0) {
        console.error(`web-smoke: FAILED, ${errors.length} error(s): ${errors[0]}`);
        process.exit(1);
    }
    console.log("web-smoke: ok");
} catch (e) {
    console.error(`web-smoke: ${e.message}`);
    process.exit(1);
}
