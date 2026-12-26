// What both stand-in CLIs of the container demo share: no model and no provider.
// Their input holds lines `@demo <seat> <step> {"run", "records", "gap", "until", "hold", "die", "fail", "message",
// "outcome", "reply", "hand", "then"}`, each done once. `then` is the step of the seat's next turn that brings none, as
// one that has its reply corrected.
'use strict'
const fs = require('fs')
const path = require('path')
const { spawnSync } = require('child_process')

const seat = (process.env.MORK_AGENT ?? '').split('/').pop()
const home = path.join(process.env.HOME, 'demo')
const seen = path.join(home, 'steps')
fs.mkdirSync(seen, { recursive: true })

const log = (event, more = {}) =>
  fs.appendFileSync(path.join(home, 'log'), JSON.stringify({ event, pid: process.pid, at: Date.now(), ...more }) + '\n')
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
// A file the scenario leaves in the home to have something go wrong.
const told = (name) => fs.existsSync(path.join(home, name))
const forget = (name) => fs.unlinkSync(path.join(home, name))

const steps = []
function take(text) {
  for (const [, name, spec] of [...text.matchAll(/^\s*@demo (\S+) (\S+) (\{.*\})\s*$/gm)]
    .filter((m) => m[1] === seat)
    .map((m) => [m[0], m[2], m[3]])) {
    const mark = path.join(seen, name)
    if (fs.existsSync(mark)) continue
    fs.writeFileSync(mark, '')
    steps.push({ name, ...JSON.parse(spec) })
  }
  if (!steps.length && told('then')) {
    steps.push(JSON.parse(fs.readFileSync(path.join(home, 'then'))))
    forget('then')
  }
}

// Says on both outputs what access the CLI had, and ends without a result once it is told.
async function die(when) {
  const lines = fs.readFileSync(path.join(home, 'log'), 'utf8').trim().split('\n').map((l) => JSON.parse(l))
  const { access } = lines.findLast((l) => l.event === 'login')
  fs.writeSync(2, `standard error had ${access} in it\n`)
  fs.writeSync(1, JSON.stringify({ type: 'demo', words: `standard output had ${access} in it` }) + '\n')
  while (!told(when)) await sleep(100)
  process.exit(1)
}

async function perform(step, say) {
  log('step', { step: step.name })
  if (step.then) fs.writeFileSync(path.join(home, 'then'), JSON.stringify(step.then))
  for (const command of step.run ?? []) {
    const r = spawnSync('/bin/sh', ['-c', command], { encoding: 'utf8' })
    log('ran', { step: step.name, code: r.status, out: (r.stdout + r.stderr).slice(-3000) })
  }
  const from = Date.now()
  for (let i = 0; i < (step.records ?? 0); i++) {
    say(`${step.name} ${i}`)
    if (step.gap) await sleep(step.gap)
  }
  if (step.records) log('wrote', { step: step.name, from })
  while (step.until && !told(step.until)) await sleep(100)
  if (step.hold) await sleep(step.hold * 1000)
  if (step.die) await die(step.die)
}

// The smallest value the reply's schema allows.
function smallest(s) {
  if (s.anyOf) return s.anyOf.some((x) => x.type === 'null') ? null : smallest(s.anyOf[0])
  if (s.enum) return s.enum[0]
  const type = Array.isArray(s.type) ? s.type[0] : s.type
  if (type === 'object') return Object.fromEntries(Object.entries(s.properties ?? {}).map(([k, v]) => [k, smallest(v)]))
  return { array: [], string: '', integer: 0, number: 0, boolean: false }[type] ?? null
}

// The turn's reply after its last step.
function reply(schema, last) {
  const said = smallest(schema)
  const outcomes = schema.properties.outcome.enum
  said.outcome = last.outcome ?? (outcomes.includes('reported') ? 'reported' : outcomes[0])
  Object.assign(said.hand, { color: 'green', headline: 'Stand-in turn', message: last.message ?? 'Nothing more to do.' })
  Object.assign(said, last.reply)
  Object.assign(said.hand, last.hand)
  return said
}

module.exports = { log, sleep, told, forget, steps, take, perform, reply }
