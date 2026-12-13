import { readdirSync } from 'node:fs'
import { run } from 'node:test'
import { spec } from 'node:test/reporters'

const files = readdirSync('test').filter(name => name.endsWith('.test.mjs')).map(name => 'test/' + name)
if (!files.length) throw Error('No web unit test files found')

const tests = run({ files })
tests.on('test:fail', () => { process.exitCode = 1 })
// Node reports an empty file as one passing test named after the file.
let ran = false
tests.on('test:pass', ({ name, skip, todo, details }) => {
  if (details.type === 'test' && !skip && !todo && !files.includes(name)) ran = true
})
tests.on('end', () => {
  if (!ran) {
    console.error('No web unit tests passed')
    process.exitCode = 1
  }
})
tests.compose(spec).pipe(process.stdout)
