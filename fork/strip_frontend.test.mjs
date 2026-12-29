import test from 'node:test'
import assert from 'node:assert/strict'
import { strip } from './strip_frontend.mjs'
const sv = (a, b) => assert.equal(strip(a, true), b)
const ts = (a, b) => assert.equal(strip(a, false).replace(/\s+/g, ' ').trim(), b)

test('if blocks', () => {
	sv('<p/>{#if $enterpriseLicense}<X/>{/if}<q/>', '<p/><q/>')
	sv('{#if $enterpriseLicense && a}<X/>{:else}<Y/>{/if}', '<Y/>')
	sv('{#if !$enterpriseLicense}<Y/>{:else}<X/>{/if}', '{#if !$enterpriseLicense}<Y/>{/if}')
	sv('{#if a || $enterpriseLicense}<Y/>{/if}', '{#if a || $enterpriseLicense}<Y/>{/if}')
	sv('{#if emptyString($enterpriseLicense)}<Y/>{:else}<X/>{/if}', '{#if emptyString($enterpriseLicense)}<Y/>{/if}')
})
test('else-if chains', () => {
	sv('{#if a}<A/>{:else if b && $enterpriseLicense}<X/>{:else}<C/>{/if}', '{#if a}<A/>{:else}<C/>{/if}')
	sv('{#if a}<A/>{:else if $enterpriseLicense}<X/>{/if}', '{#if a}<A/>{/if}')
	sv('{#if a}<A/>{:else if $enterpriseLicense}<X/>{:else if c}<C/>{/if}', '{#if a}<A/>{:else if c}<C/>{/if}')
	sv('{#if $enterpriseLicense}<X/>{:else if c}<C/>{/if}', '{#if c}<C/>{/if}')
	sv('{#if a}<A/>{:else if !$enterpriseLicense}<B/>{:else}<X/>{/if}', '{#if a}<A/>{:else if !$enterpriseLicense}<B/>{/if}')
})
test('unrelated conditions are kept', () => {
	sv('{#if false}<A/>{/if}{#if a}<B/>{:else}<C/>{/if}', '{#if false}<A/>{/if}{#if a}<B/>{:else}<C/>{/if}')
})
test('const tags stay in a block', () => {
	sv('{#if $enterpriseLicense}<X/>{:else}{@const a = 1}{a}{/if}', '{#if true}{@const a = 1}{a}{/if}')
})
test('script', () => {
	ts('if (get(enterpriseLicense)) { x() } y()', '{} y()')
	ts("const a = $enterpriseLicense ? 'x' : 'y'", "const a = ('y')")
	ts('function f() { if (!$enterpriseLicense) { warn(); return } x(); z() }', 'function f() { { warn(); return } }')
	ts('function f() { g(); if (!$enterpriseLicense) return 1; x(); function g() {} function h() { x() } }', 'function f() { g(); return 1; function g() {} }')
	ts('if (a) { x() }', 'if (a) { x() }')
})
