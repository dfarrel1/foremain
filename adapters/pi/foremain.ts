// foremain: managed file
/**
 * foremAIn for pi: forwards pi's events to `foremain hook --harness pi <event>`
 * and acts on what it prints. Every decision is made in `foremain`; this file
 * only wires events (design section 6).
 *
 * | pi event                         | foremAIn event   |
 * |----------------------------------|------------------|
 * | first before_agent_start         | session.start    |
 * | later before_agent_start         | prompt.submit    |
 * | tool_call                        | tool.before      |
 * | agent_end                        | turn.end         |
 * | session_before_compact           | context.compact  |
 * | session_shutdown                 | session.end      |
 *
 * It sets FOREMAIN_HARNESS=pi and FOREMAIN_SESSION_ID=<pi session id> (and the
 * AGENT_* names today's bus tools read) in pi's environment, so `foremain`
 * commands run from pi's bash tool post, read and raise asks as this session.
 *
 * Installed by `foremain adapter install pi --apply`; removed by
 * `foremain adapter uninstall pi --apply`. Do not edit: install replaces this
 * file when it changes. `FOREMAIN_BIN` names the binary when it is not
 * `foremain` on PATH.
 */

import { spawnSync } from "node:child_process";

// The parts of pi's extension API this file uses, declared here so the file
// type-checks without pi's package installed.
interface Ui {
	notify(message: string, level?: "info" | "warning" | "error"): void;
}
interface Ctx {
	cwd: string;
	hasUI?: boolean;
	ui?: Ui;
	sessionManager: {
		getSessionId(): string;
		getSessionFile?(): string | undefined;
	};
}
interface CustomMessage {
	customType: string;
	content: string;
	display: boolean;
}
interface PiEvent {
	reason?: string;
	messageType?: string;
	toolName?: string;
	input?: unknown;
}
interface ExtensionAPI {
	on(event: string, handler: (event: PiEvent, ctx: Ctx) => unknown): void;
	sendUserMessage(content: string, options?: { deliverAs?: "steer" | "followUp" }): void;
	sendMessage(
		message: CustomMessage,
		options?: { deliverAs?: "steer" | "followUp" | "nextTurn"; triggerTurn?: boolean },
	): void;
}

/** What `foremain hook --harness pi` prints (crates/foremain-adapters/src/pi.rs). */
interface Out {
	block?: boolean;
	reason?: string;
	message?: string;
	notify?: string;
	sendBack?: string;
}

const BIN = process.env.FOREMAIN_BIN || "foremain";

export default function (pi: ExtensionAPI) {
	let started = false; // the first prompt of this session has been forwarded
	let sentBack = false; // the running turn was started by a foremAIn send-back
	let warned = false; // the person was told foremain could not run

	function notify(ctx: Ctx, text: string | undefined, level: "info" | "warning" = "info") {
		if (text && ctx.hasUI !== false && ctx.ui) ctx.ui.notify(text, level);
	}

	function call(event: string, ctx: Ctx, fields: Record<string, unknown>): Out {
		const input = JSON.stringify({
			session_id: ctx.sessionManager.getSessionId(),
			cwd: ctx.cwd,
			session_file: ctx.sessionManager.getSessionFile?.(),
			...fields,
		});
		const r = spawnSync(BIN, ["hook", "--harness", "pi", event], {
			input,
			encoding: "utf8",
			cwd: ctx.cwd,
			timeout: event === "turn.end" ? 600_000 : 30_000,
		});
		if (r.error) {
			// No binary: pi runs on without foremAIn, and the person is told once.
			if (!warned) {
				warned = true;
				notify(ctx, `foremain could not run (${r.error.message}); foremAIn's guards and delivery are off in this pi session. Fix: put foremain on PATH or set FOREMAIN_BIN, then run foremain doctor`, "warning");
			}
			return {};
		}
		let out: Out = {};
		const text = (r.stdout || "").trim();
		if (text) {
			try {
				out = JSON.parse(text) as Out;
			} catch {
				out = {};
			}
		}
		if (r.status === 2 && !out.block) {
			out.block = true;
			out.reason = (r.stderr || "").trim() || "Refused by foremain";
		}
		return out;
	}

	pi.on("session_start", async (_event, ctx) => {
		started = false;
		sentBack = false;
		const id = ctx.sessionManager.getSessionId();
		process.env.FOREMAIN_HARNESS = "pi";
		process.env.FOREMAIN_SESSION_ID = id;
		process.env.AGENT_PROVIDER = "pi";
		process.env.AGENT_SESSION_ID = id;
	});

	pi.on("before_agent_start", async (event, ctx) => {
		if (event.messageType && event.messageType !== "user") return;
		const first = !started;
		started = true;
		sentBack = false;
		const out = call(first ? "session.start" : "prompt.submit", ctx, {
			hook_event_name: first ? "SessionStart" : "UserPromptSubmit",
		});
		notify(ctx, out.notify);
		if (!out.message) return;
		return { message: { customType: "foremain", content: out.message, display: true } };
	});

	pi.on("tool_call", async (event, ctx) => {
		const out = call("tool.before", ctx, {
			hook_event_name: "tool_call",
			tool_name: event.toolName,
			tool_input: event.input,
		});
		if (out.block) return { block: true, reason: out.reason };
		return;
	});

	pi.on("agent_end", async (_event, ctx) => {
		const out = call("turn.end", ctx, {
			hook_event_name: "agent_end",
			stop_hook_active: sentBack,
		});
		notify(ctx, out.notify);
		sentBack = Boolean(out.sendBack);
		if (out.sendBack) pi.sendUserMessage(out.sendBack, { deliverAs: "followUp" });
	});

	pi.on("session_before_compact", async (event, ctx) => {
		const out = call("context.compact", ctx, {
			hook_event_name: "session_before_compact",
			reason: event.reason,
		});
		notify(ctx, out.notify);
		if (out.message) {
			pi.sendMessage(
				{ customType: "foremain", content: out.message, display: true },
				{ deliverAs: "nextTurn" },
			);
		}
	});

	pi.on("session_shutdown", async (event, ctx) => {
		call("session.end", ctx, { hook_event_name: "session_shutdown", reason: event.reason });
	});
}
