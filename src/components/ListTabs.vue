<script setup lang="ts">
import { nextTick, ref } from 'vue'
import { LayoutGrid, List, Plus, X } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { t } from '../i18n'
import { openContextMenu } from '../utils/contextMenu'
import { tabMenu } from '../utils/menus'

const show = useShowStore()
const renaming = ref<string | null>(null)
const draft = ref('')
const input = ref<HTMLInputElement[]>()

async function startRename(id: string, name: string) {
  if (!show.canEdit) return
  renaming.value = id
  draft.value = name
  await nextTick()
  input.value?.[0]?.select()
}

function commit() {
  if (renaming.value && draft.value.trim()) show.renameList(renaming.value, draft.value.trim())
  renaming.value = null
}

// ---------- drag to reorder (pointer based: HTML5 DnD conflicts with OS file drop in WebView2) ----------
const nav = ref<HTMLElement>()
/** tab being dragged and the position it would land at (index before the move) */
const dragId = ref<string | null>(null)
const dropIndex = ref<number | null>(null)
/** a drag just ended: the click that follows must not switch tabs */
let suppressClick = false

function onTabDown(e: MouseEvent, id: string) {
  if (e.button !== 0 || !show.canEdit || renaming.value) return
  if ((e.target as HTMLElement).closest('button, input')) return
  const sx = e.clientX
  const move = (ev: MouseEvent) => {
    if (!dragId.value) {
      if (Math.abs(ev.clientX - sx) < 5) return
      dragId.value = id
    }
    dropIndex.value = indexAt(ev.clientX)
  }
  const up = () => {
    window.removeEventListener('mousemove', move)
    window.removeEventListener('mouseup', up)
    if (dragId.value && dropIndex.value !== null) {
      show.moveList(dragId.value, dropIndex.value)
      suppressClick = true
      setTimeout(() => (suppressClick = false), 0)
    }
    dragId.value = null
    dropIndex.value = null
  }
  window.addEventListener('mousemove', move)
  window.addEventListener('mouseup', up)
}

/** insertion index for a pointer x: before the first tab whose middle is to the right */
function indexAt(x: number): number {
  const tabs = [...(nav.value?.querySelectorAll<HTMLElement>('.tab') ?? [])]
  const i = tabs.findIndex((el) => {
    const r = el.getBoundingClientRect()
    return x < r.left + r.width / 2
  })
  return i < 0 ? tabs.length : i
}

function onTabClick(id: string) {
  if (!suppressClick) show.setActiveList(id)
}
</script>

<template>
  <nav ref="nav" class="tabs" :class="{ dragging: !!dragId }" role="tablist" :aria-label="t('tabs.lists')">
    <div
      v-for="(l, i) in show.lists"
      :key="l.id"
      class="tab"
      :class="{
        on: l.id === show.activeList.id,
        cart: l.kind === 'cart',
        moving: dragId === l.id,
        renaming: renaming === l.id,
        'drop-before': dragId && dropIndex === i,
        'drop-after': dragId && dropIndex === show.lists.length && i === show.lists.length - 1,
      }"
      role="tab"
      :aria-selected="l.id === show.activeList.id"
      tabindex="0"
      @mousedown="onTabDown($event, l.id)"
      @click="onTabClick(l.id)"
      @keydown.enter.stop.prevent="show.setActiveList(l.id)"
      @dblclick="startRename(l.id, l.name)"
      @contextmenu="openContextMenu($event, tabMenu(l, i, () => startRename(l.id, l.name)))"
      :title="l.name + ' · ' + t(l.kind === 'cart' ? 'tabs.cartTitle' : 'tabs.listTitle') + ' · ' + t('tabs.moveHint')"
    >
      <component :is="l.kind === 'cart' ? LayoutGrid : List" class="ico" :size="14" />
      <input v-if="renaming === l.id" ref="input" v-model="draft" @blur="commit" @keydown.enter="commit" @keydown.esc="renaming = null" @click.stop />
      <span v-else class="nm">{{ l.name }}</span>
      <template v-if="l.id === show.activeList.id && show.canEdit">
        <button v-if="show.lists.length > 1" class="mini" @click.stop="show.deleteList(l.id)" :title="t('tabs.delete')" :aria-label="t('tabs.delete') + ' ' + l.name"><X :size="13" /></button>
      </template>
    </div>
    <span v-if="show.canEdit" class="adds">
      <button class="add" @click="show.addList('list')" :title="t('tabs.addList')"><Plus :size="13" /> {{ t('tabs.list') }}</button>
      <button class="add" @click="show.addList('cart')" :title="t('tabs.addCart')"><Plus :size="13" /> {{ t('tabs.cart') }}</button>
    </span>
  </nav>
</template>

<style scoped>
.tabs {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  overflow-x: auto;
  min-height: 30px;
  scrollbar-width: thin;
}
/* tabs shrink to an ellipsis before the strip scrolls */
.tab {
  flex: 0 1 auto;
  min-width: 72px;
  max-width: 200px;
}
.tab .nm {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.tab .ico,
.mini {
  flex: none;
}
.tab.renaming {
  flex: none;
  max-width: none;
}
/* the add buttons stay in view when the strip does scroll */
.adds {
  flex: none;
  display: flex;
  align-items: flex-end;
  position: sticky;
  right: 0;
  background: var(--bg);
}
.tab {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 10px;
  border: 1px solid var(--line);
  border-bottom: none;
  border-radius: 8px 8px 0 0;
  background: var(--bg);
  color: var(--text-2);
  cursor: pointer;
  white-space: nowrap;
}
.tab {
  position: relative;
  user-select: none;
}
.tabs.dragging .tab {
  cursor: grabbing;
}
.tab.moving {
  opacity: 0.5;
}
/* where the dragged tab will land */
.tab.drop-before::before,
.tab.drop-after::after {
  content: '';
  position: absolute;
  top: 2px;
  bottom: 0;
  width: 3px;
  border-radius: 2px;
  background: var(--accent);
}
.tab.drop-before::before {
  left: -3px;
}
.tab.drop-after::after {
  right: -3px;
}
.tab.on {
  background: var(--bg-2);
  color: var(--text);
  font-weight: 600;
}
.tab.cart .ico {
  color: #b48cf2;
}
.ico {
  color: var(--accent);
}
.tab input {
  width: 130px;
  padding: 1px 4px;
}
.mini {
  /* 24×24 px target (WCAG 2.2) around a small icon */
  min-width: 24px;
  min-height: 24px;
  margin: -4px -6px -4px 0;
  padding: 0;
  justify-content: center;
  font-size: 12px;
  border: none;
  background: none;
  color: var(--text-3);
}
.mini:hover {
  color: var(--text);
}
.add {
  margin-left: 6px;
  margin-bottom: 3px;
  min-height: 24px;
  padding: 2px 8px;
  font-size: 12px;
  color: var(--text-2);
}
</style>
