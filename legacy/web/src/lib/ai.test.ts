import { expect, test } from 'bun:test'
import { facets } from './ai'

test('загрузчик фильтрует только моды', () => {
  expect(facets('mod', '1.20.1', 'fabric')).toEqual([['project_type:mod'], ['versions:1.20.1'], ['categories:fabric']])
  expect(facets('shader', '1.20.1', 'fabric')).toEqual([['project_type:shader'], ['versions:1.20.1']])
})
