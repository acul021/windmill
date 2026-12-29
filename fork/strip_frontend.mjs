// Remove frontend code that needs a positive license check, which the Windmill LICENSE
// puts under the proprietary license. Conditions are evaluated with no license present;
// a branch that can then never run is deleted. Undecided conditions are kept.
//
// Usage: node strip_frontend.mjs [--check] DIR...
import { readFileSync, writeFileSync, readdirSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse } from 'svelte/compiler'

const UNKNOWN = Symbol('unknown')
const isStore = (n) => n?.type === 'Identifier' && n.name === '$enterpriseLicense'
const isGet = (n) =>
	n?.type === 'CallExpression' &&
	n.callee.name === 'get' &&
	n.arguments[0]?.type === 'Identifier' &&
	n.arguments[0].name === 'enterpriseLicense'

/** The value of an expression without a license, or UNKNOWN. */
export function evaluate(n) {
	if (!n) return UNKNOWN
	if (isStore(n) || isGet(n)) return undefined
	switch (n.type) {
		case 'Literal':
			return n.value
		case 'Identifier':
			return n.name === 'undefined' ? undefined : UNKNOWN
		case 'ParenthesizedExpression':
		case 'TSNonNullExpression':
		case 'TSAsExpression':
			return evaluate(n.expression)
		case 'ChainExpression':
			return evaluate(n.expression)
		case 'MemberExpression':
			return n.optional && evaluate(n.object) === undefined ? undefined : UNKNOWN
		case 'CallExpression':
			if (n.callee.name === 'emptyString' && evaluate(n.arguments[0]) === undefined) return true
			return n.callee.type === 'MemberExpression' ? evaluate(n.callee) : UNKNOWN
		case 'UnaryExpression': {
			const v = evaluate(n.argument)
			return n.operator === '!' && v !== UNKNOWN ? !v : UNKNOWN
		}
		case 'BinaryExpression': {
			const [a, b] = [evaluate(n.left), evaluate(n.right)]
			if (a === UNKNOWN || b === UNKNOWN) return UNKNOWN
			return { '===': a === b, '!==': a !== b, '==': a == b, '!=': a != b }[n.operator] ?? UNKNOWN
		}
		case 'LogicalExpression': {
			const [a, b] = [evaluate(n.left), evaluate(n.right)]
			const known = (v) => v !== UNKNOWN
			if (n.operator === '&&') {
				if (known(a)) return a ? b : a
				return known(b) && !b ? false : UNKNOWN // only its truthiness is used
			}
			if (n.operator === '||') {
				if (known(a)) return a ? a : b
				return known(b) && b ? true : UNKNOWN
			}
			return known(a) ? (a ?? b) : UNKNOWN
		}
	}
	return UNKNOWN
}

function mentionsLicense(node) {
	let hit = false
	walk(node, (n) => {
		if (isStore(n) || isGet(n)) hit = true
	})
	return hit
}

/** Truth of a test, decided only when the license is part of it. */
function verdict(test) {
	if (!mentionsLicense(test)) return UNKNOWN
	const v = evaluate(test)
	return v === UNKNOWN ? UNKNOWN : !!v
}

function walk(node, visit) {
	if (!node || typeof node !== 'object') return
	if (Array.isArray(node)) return node.forEach((n) => walk(n, visit))
	if (typeof node.type === 'string' && visit(node) === false) return
	for (const key in node) {
		if (key === 'loc' || key === 'parent' || key === 'metadata' || key.endsWith('Comments')) continue
		walk(node[key], visit)
	}
}

const EXITS = new Set(['ReturnStatement', 'ThrowStatement'])
const leaves = (s) =>
	EXITS.has(s.type) || (s.type === 'BlockStatement' && s.body.length > 0 && leaves(s.body.at(-1)))

export function strip(source, isSvelte) {
	const [open, close] = isSvelte ? ['', ''] : ['<script lang="ts">', '</script>']
	let src = open + source + close
	for (let pass = 0; pass < 30; pass++) {
		const edits = []
		const cut = (start, end, text = '') => edits.push({ start, end, text })
		const text = (n) => src.slice(n.start, n.end)
		const endOf = (fragment, fallback) => fragment.nodes.at(-1)?.end ?? fallback

		const ifBlock = (b, close) => {
			const v = verdict(b.test)
			const afterTest = src.indexOf('}', b.test.end) + 1
			const bodyEnd = endOf(b.consequent, afterTest)
			const alt = b.alternate
			const altIf = alt?.nodes.length === 1 && alt.nodes[0].type === 'IfBlock' && alt.nodes[0].elseif
				? alt.nodes[0] : undefined
			if (v === UNKNOWN) return true
			if (v === true) {
				if (!alt) return true
				cut(bodyEnd, close)
				return false
			}
			if (b.elseif) {
				const head = src.lastIndexOf('{:else', b.test.start)
				const next = alt ? src.indexOf('{:else', bodyEnd) : close
				cut(head, next)
			} else if (altIf) {
				cut(b.test.start, altIf.test.start)
			} else if (alt) {
				const from = src.indexOf('}', src.indexOf('{:else', bodyEnd)) + 1
				const inner = src.slice(from, close)
				const scoped = alt.nodes.some((n) => n.type === 'ConstTag' || n.type === 'SnippetBlock')
				cut(b.start, b.end, scoped ? `{#if true}${inner}{/if}` : inner)
			} else {
				cut(b.start, b.end)
			}
			return false
		}

		const visitIf = (b, close) => {
			if (!ifBlock(b, close)) return
			walk(b.test, visit)
			walk(b.consequent, visit)
			const only = b.alternate?.nodes.length === 1 ? b.alternate.nodes[0] : undefined
			if (only?.type === 'IfBlock' && only.elseif) visitIf(only, close)
			else walk(b.alternate, visit)
		}

		const statements = (body) => {
			for (const [i, s] of body.entries()) {
				if (s.type !== 'IfStatement' || i === body.length - 1) continue
				if (verdict(s.test) === true && leaves(s.consequent)) {
					// Always taken, so its body replaces it, and all that follows needs a license.
					// Function declarations are hoisted: keep those that earlier code names.
					const earlier = src.slice(body[0].start, s.end)
					const kept = body.slice(i + 1).filter(
						(r) => r.type === 'FunctionDeclaration' && new RegExp(`\\b${r.id.name}\\b`).test(earlier)
					)
					cut(s.start, body.at(-1).end, [s.consequent, ...kept].map(text).join('\n'))
					return
				}
			}
		}

		const visit = (n) => {
			if (n.type === 'IfBlock') {
				visitIf(n, n.end - '{/if}'.length)
				return false
			}
			if (n.type === 'IfStatement') {
				const v = verdict(n.test)
				if (v === false) {
					cut(n.start, n.end, n.alternate ? text(n.alternate) : '{}')
					return false
				}
				if (v === true && n.alternate) {
					cut(n.consequent.end, n.end)
					return false
				}
			}
			if (n.type === 'ConditionalExpression') {
				const v = verdict(n.test)
				if (v !== UNKNOWN) {
					cut(n.start, n.end, `(${text(v ? n.consequent : n.alternate)})`)
					return false
				}
			}
			if (n.type === 'BlockStatement') {
				const before = edits.length
				statements(n.body)
				if (edits.length > before) return false
			}
		}

		const ast = parse(src, { modern: true })
		walk([ast.fragment, ast.instance, ast.module], visit)
		if (edits.length === 0) {
			return src.slice(open.length, src.length - close.length)
		}
		edits.sort((a, b) => a.start - b.start)
		let out = ''
		let last = 0
		for (const e of edits) {
			if (e.start < last) continue
			out += src.slice(last, e.start) + e.text
			last = e.end
		}
		src = out + src.slice(last)
	}
	throw new Error('no fixed point after 30 passes')
}

function* files(path) {
	if (statSync(path).isFile()) return yield path
	for (const name of readdirSync(path)) {
		if (name === 'node_modules' || name === 'gen' || name.startsWith('.svelte-kit')) continue
		yield* files(join(path, name))
	}
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const args = process.argv.slice(2)
	const check = args.includes('--check')
	let read = 0, changed = 0, failed = 0
	for (const dir of args.filter((a) => a !== '--check'))
		for (const f of files(dir)) {
			if (!/\.(svelte|ts)$/.test(f) || /\.(test|d)\.ts$/.test(f)) continue
			const src = readFileSync(f, 'utf8')
			if (!src.includes('enterpriseLicense')) continue
			read++
			try {
				const out = strip(src, f.endsWith('.svelte'))
				if (out === src) continue
				changed++
				if (check) console.log(`${f}: holds code to remove`)
				else writeFileSync(f, out)
			} catch (e) {
				failed++
				console.error(`${f}: ${e.message.split('\n')[0]}`)
			}
		}
	console.log(`${read} files with license checks, ${changed} ${check ? 'to change' : 'changed'}, ${failed} problems`)
	process.exit(failed || (check && changed) ? 1 : 0)
}
