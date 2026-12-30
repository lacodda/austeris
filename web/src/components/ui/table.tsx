import type { ButtonHTMLAttributes, HTMLAttributes, Ref, TdHTMLAttributes, ThHTMLAttributes } from 'react'
import { cva, type VariantProps } from 'class-variance-authority'
import { cn } from 'dowel-ui'
import { ScrollArea } from './scroll-area'
import { ariaSort, type Sort } from './table-sort'

/*
 * A table of rows, and the heading that reorders them.
 *
 * Parts rather than a `columns` prop, and that is the decision worth stating:
 * a `<DataTable columns={…} rows={…} />` is quicker to write for the first
 * table and then owns every cell in the product forever. The moment one column
 * needs a Badge, another a link, and a third the row's own menu, the prop
 * grows a `render` for each - at which point it is JSX with extra steps, spelt
 * in a shape only this component understands.
 *
 * So the parts are the ones HTML already has, dressed: a caller writes
 * `<TableRow>` and `<TableCell>` and puts whatever it likes inside. What is
 * bought by having them here rather than in the product is that every table of
 * the line has the same row height, the same heading, the same hairline and
 * the same behaviour when a column is sorted - and that a heading that sorts
 * announces it, which is the part hand-rolled tables get wrong.
 *
 * The sorting arithmetic is next door in `table-sort`, with no React in it -
 * a product that sorts on the server imports that and never this.
 *
 * `<TableScroll>` exists because a table cannot scroll itself: `overflow` on a
 * `<table>` does nothing, so the wrapper is not decoration but the only place
 * a scrollbar can live. It is also what makes the sticky heading work, since
 * `position: sticky` needs a scroll container to stick inside.
 */

/*
 * Row height follows the density of the region, like every other control.
 *
 * This had a `density` prop of its own, with its own words - `base` and
 * `dense` - which made "density" mean two different things in one set: an
 * attribute on a container for fields, a prop on this one element for rows. A
 * product wanting a tight screen had to know both and set both, and a table
 * inside a compact form stayed comfortable unless somebody remembered.
 *
 * Now it reads `--row-cell`, so `data-density="compact"` on anything above it
 * tightens the rows with everything else. The font does not shrink with it:
 * shrinking the text too is how a dense table becomes an unreadable one.
 */
export const tableVariants = cva(
  'w-full border-collapse text-left text-sm [&_td]:py-row [&_th]:py-row',
)

export interface TableProps
  extends HTMLAttributes<HTMLTableElement>,
    VariantProps<typeof tableVariants> {}

export function Table({ className, ...props }: TableProps) {
  return <table className={cn(tableVariants(), className)} {...props} />
}

export interface TableScrollProps extends HTMLAttributes<HTMLDivElement> {
  /** Names the box, which becomes a tab stop when the table is wider or
   * taller than it: "Works". Leave it out and the stop is the box alone, as a
   * browser's own scroller is - a reader tabbing onto it then hears the
   * table and nothing that says what it is. */
  label?: string
  /** The scrolling element, for a product that sets or reads its position. */
  viewportRef?: Ref<HTMLDivElement>
}

/** The scroll container a table needs, and the one a sticky heading sticks in.
 *
 * A ScrollArea, so the bar is laid over the table and takes no room: a table
 * that grows past the fold does not shift the column beside it, and one wider
 * than its box does not grow a strip under its last row. The browser's bar,
 * however thin the theme draws it, takes that room wherever the platform
 * draws one. `className` is the box's - its width, its height or its ceiling,
 * which is what a sticky heading sticks inside; the rest of the props are the
 * scrolling element's. */
export function TableScroll({ label, viewportRef, className, children, ...props }: TableScrollProps) {
  return (
    <ScrollArea
      render={<div {...(label === undefined ? {} : { role: 'group', 'aria-label': label })} {...props} />}
      viewportRef={viewportRef}
      className={cn('w-full', className)}
    >
      {children}
    </ScrollArea>
  )
}

export interface TableHeadProps extends HTMLAttributes<HTMLTableSectionElement> {
  /** Keep the heading in view while the body scrolls under it, with a hairline
   * under it that moves with it.
   *
   * Off by default. A sticky heading needs a container with a height to stick
   * inside; switched on by default it would silently do nothing in the common
   * case - a table that scrolls with the page - and look broken in the other. */
  sticky?: boolean
}

/*
 * The hairline under a sticky heading is drawn by its cells, not by its row.
 *
 * Under `border-collapse` a row's border is not the row's: it belongs to the
 * table's grid of borders, which stays where the table laid it out. The
 * heading's cells stick and the line under them does not - it scrolls away
 * with the first row, and the rows then slide under a heading with no edge.
 * kilna drew `border-b border-line` on its heading row and watched it go.
 *
 * So a sticky heading clears every border its rows carry and paints the line
 * at the foot of each cell instead, where it travels with the cell. It is a
 * background image rather than a shadow or a border: a held corner cell sets
 * its own ground colour and often a shadow of its own, and neither of those
 * is touched by an image under them both - the line stays under a cell that
 * paints its own colour, and a cell's shadow is still its own.
 */
const stuckHairline = [
  '[&_tr]:border-b-0',
  '[&_th]:[background-image:linear-gradient(var(--color-line),var(--color-line))]',
  '[&_th]:[background-size:100%_1px]',
  '[&_th]:[background-position:bottom]',
  '[&_th]:[background-repeat:no-repeat]',
]

export function TableHead({ sticky = false, className, ...props }: TableHeadProps) {
  return (
    <thead
      className={cn(
        'text-xs text-dim',
        // The heading needs its own ground when it is sticky: transparent, it
        // would have the body's rows sliding visibly beneath its text. The
        // layer is read from the variable, because the ladder is not a
        // Tailwind namespace: `z-sticky` compiled to nothing, and the body's
        // pinned cells slid over the heading.
        sticky && ['sticky top-0 [z-index:var(--z-sticky)] bg-bg', ...stuckHairline],
        className,
      )}
      {...props}
    />
  )
}

export function TableBody({ className, ...props }: HTMLAttributes<HTMLTableSectionElement>) {
  return <tbody className={cn('', className)} {...props} />
}

export interface TableRowProps extends HTMLAttributes<HTMLTableRowElement> {
  /** The row the reader has picked out - the one open in the panel beside the
   * table, the one a keyboard cursor is on. Not a hover state. */
  selected?: boolean
}

export function TableRow({ selected = false, className, ...props }: TableRowProps) {
  return (
    <tr
      // Announced rather than only drawn: a row picked out by colour alone is
      // a row nobody using a screen reader knows about.
      aria-selected={selected || undefined}
      className={cn(
        'border-b border-line transition-colors last:border-b-0',
        selected ? 'bg-accent-soft forced-selected' : 'hover:bg-soft',
        className,
      )}
      {...props}
    />
  )
}

export interface TableCellProps extends TdHTMLAttributes<HTMLTableCellElement> {
  /** Right-align and use the lining figures. For a column of numbers, and the
   * reason it is a prop rather than a class the caller adds: a column of
   * numbers that is not aligned is the most common defect in a table, and the
   * one nobody files a bug about. */
  numeric?: boolean
}

export function TableCell({ numeric = false, className, ...props }: TableCellProps) {
  return (
    <td
      className={cn('px-3 align-middle', numeric && 'text-right tabular-nums', className)}
      {...props}
    />
  )
}

export interface TableHeaderProps extends ThHTMLAttributes<HTMLTableCellElement> {
  /** Right-align the heading, to sit over a `numeric` column of cells. */
  numeric?: boolean
}

/** A plain heading, for a column that does not sort. */
export function TableHeader({ numeric = false, className, ...props }: TableHeaderProps) {
  return (
    <th
      scope="col"
      className={cn(
        'px-3 font-medium',
        numeric && 'text-right tabular-nums',
        className,
      )}
      {...props}
    />
  )
}

export interface TableSortButtonProps
  extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'onClick' | 'type'> {
  /** This column's id - the key the accessor sorts by. */
  column: string
  /** What is sorted now, across the whole table. */
  sort: Sort | undefined
  /** Called with this column's id when the button is pressed. The product
   * decides what comes next - the table does not sort or flip the direction. */
  onSortChange: (column: string) => void
}

/** The button that reorders a column, for a heading that holds more than it.
 *
 * `TableSortHeader` is this inside a `<th>`, and it takes the whole cell: its
 * children are the button's words. A heading that also carries a funnel, a
 * resize grip or a menu cannot put them there - a button inside a button is
 * not a control a browser or a reader can press - so it writes its own
 * `TableHeader` and puts this beside them:
 *
 * ```tsx
 * <TableHeader aria-sort={ariaSort(sort, 'stage')} className="group">
 *   <span className="flex items-center gap-1">
 *     <TableSortButton column="stage" sort={sort} onSortChange={reorder}>{t('stage')}</TableSortButton>
 *     <FilterPopover … />
 *   </span>
 * </TableHeader>
 * ```
 *
 * `aria-sort` stays on the cell, where it describes the column; `ariaSort`
 * from `table-sort` gives the value, and nothing at all on a column that is
 * not the sorted one.
 *
 * The arrow is `aria-hidden`, because `aria-sort` on the cell already says
 * which way the column points - a reader would otherwise hear the direction
 * twice, once as a word and once as a character nobody meant to publish.
 *
 * It wears the case of the heading it stands in. A browser sets a button's
 * `text-transform` to `none` whatever is around it, so in VirtualGrid's
 * uppercase caption the sorted columns came out in title case beside the
 * plain ones - "Name Items SHARE On disk" in midda. */
export function TableSortButton({
  column,
  sort,
  onSortChange,
  className,
  children,
  ...props
}: TableSortButtonProps) {
  const active = sort?.column === column

  return (
    <button
      type="button"
      data-sorted={active ? sort.direction : undefined}
      onClick={() => onSortChange(column)}
      className={cn(
        // `min-w-0`, and the words truncate: a column dragged narrower than
        // its heading shows the start of the name and keeps the arrow, rather
        // than pushing a funnel beside it out of the cell.
        'group/sort -mx-1 inline-flex min-w-0 cursor-pointer items-center gap-1 rounded-sm px-1 [text-transform:inherit]',
        'transition-colors hover:text-text',
        'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent',
        active && 'text-text',
        className,
      )}
      {...props}
    >
      <span className="truncate">{children}</span>
      <span
        aria-hidden
        className={cn(
          'shrink-0 text-2xs transition-opacity',
          // The arrow of the unsorted column appears on hover rather than
          // never: a heading that gives no sign it can be clicked is one
          // nobody clicks. It stays out of the way until the pointer is on
          // it, so a table of eight columns is not a row of eight arrows.
          active ? 'opacity-100' : 'opacity-0 group-hover/sort:opacity-40',
        )}
      >
        {active && sort.direction === 'desc' ? '▼' : '▲'}
      </span>
    </button>
  )
}

export interface TableSortHeaderProps extends Omit<TableHeaderProps, 'onClick'> {
  /** This column's id - the key the accessor sorts by. */
  column: string
  /** What is sorted now, across the whole table. */
  sort: Sort | undefined
  /** Called with this column's id when the heading is clicked. The product
   * decides what comes next - the table does not sort or flip the direction. */
  onSortChange: (column: string) => void
}

/** A heading that reorders the table when clicked.
 *
 * A real `<button>` inside the `<th>`, not a click handler on the cell: the
 * cell is not focusable, gets no keyboard, and announces nothing. This is the
 * part a hand-rolled table almost always gets wrong, and it is invisible to
 * everyone who reorders with a mouse.
 *
 * The button takes the whole cell, so its children are its words. A heading
 * that holds anything else as well - a funnel, a resize grip - is a
 * `TableHeader` with a `TableSortButton` in it. */
export function TableSortHeader({
  column,
  sort,
  onSortChange,
  numeric = false,
  className,
  children,
  ...props
}: TableSortHeaderProps) {
  return (
    <th
      scope="col"
      // Only on the sorted column. `aria-sort="none"` on every other heading
      // is valid and gets announced by some readers on every cell.
      aria-sort={ariaSort(sort, column)}
      className={cn('px-3 font-medium', numeric && 'tabular-nums', className)}
      {...props}
    >
      <TableSortButton
        column={column}
        sort={sort}
        onSortChange={onSortChange}
        // The whole cell is the target, less the padding the button lends
        // back to its own focus ring.
        className={cn('w-[calc(100%+0.5rem)]', numeric && 'justify-end')}
      >
        {children}
      </TableSortButton>
    </th>
  )
}

/** What the table says when it has no rows.
 *
 * A row spanning every column rather than a block below the table, so the
 * heading stays where it is and the table does not change shape between having
 * rows and not. `colSpan` is required: without it the message sits under the
 * first column and the rest of the header hangs over nothing. */
export interface TableEmptyProps extends TdHTMLAttributes<HTMLTableCellElement> {
  /** How many columns the message spans: the table's column count. */
  colSpan: number
}

export function TableEmpty({ colSpan, className, ...props }: TableEmptyProps) {
  return (
    <tr>
      <td
        colSpan={colSpan}
        className={cn('px-3 py-10 text-center text-sm text-dim', className)}
        {...props}
      />
    </tr>
  )
}
