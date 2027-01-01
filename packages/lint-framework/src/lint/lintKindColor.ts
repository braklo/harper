import type { LintKind } from 'harper.js';
import { getContrastingTextColor } from './utils';

export type { LintKind } from 'harper.js';

// First, define the color map as a constant
const LINT_KIND_COLORS = {
	Agreement: '#228B22', // Forest green
	BoundaryError: '#8B4513', // Saddle brown
	Capitalization: '#540D6E', // Deep purple
	Eggcorn: '#FF8C00', // Dark orange
	Enhancement: '#0EAD69', // Green
	Formatting: '#7D3C98', // Amethyst purple
	Grammar: '#9B59B6', // Medium purple
	Malapropism: '#C71585', // Medium violet red
	Miscellaneous: '#3BCEAC', // Turquoise
	Nonstandard: '#008B8B', // Dark cyan
	Punctuation: '#D4850F', // Dark orange
	Readability: '#2E8B57', // Sea green
	Redundancy: '#4682B4', // Steel blue
	Regionalism: '#C061CB', // Vibrant purple
	Repetition: '#00A67C', // Green-cyan
	Spelling: '#EE4266', // Pink-red
	Style: '#FFD23F', // Yellow
	Typo: '#FF6B35', // Vibrant orange-red
	Usage: '#1E90FF', // Dodger blue
	WordChoice: '#228B22', // Forest green
	WordOrder: '#4D4DFF', // Royal blue
} as const satisfies Record<LintKind, string>;

/** Not a kind of Harper's: marks a whole stretch of text in a language that is not installed. */
export const UNKNOWN_LANGUAGE_KIND = 'UnknownLanguage';
const UNKNOWN_LANGUAGE_COLOR = '#808080'; // Grey, readable on light and dark pages

// Export the array of all lint kind names
export const LINT_KINDS = Object.keys(LINT_KIND_COLORS) as LintKind[];

// The main function that uses the map
export function lintKindColor(lintKindKey: string): string {
	if (lintKindKey === UNKNOWN_LANGUAGE_KIND) return UNKNOWN_LANGUAGE_COLOR;
	const color = LINT_KIND_COLORS[lintKindKey as LintKind];
	if (!color) {
		throw new Error(`Unexpected lint kind: ${lintKindKey}`);
	}
	return color;
}

export function lintKindTextColor(lintKindKeyOrColor: string): 'black' | 'white' {
	const color = LINT_KIND_COLORS[lintKindKeyOrColor as LintKind] ?? lintKindKeyOrColor;
	return getContrastingTextColor(color);
}

/** The background behind a highlight. A whole stretch of text is only underlined. */
export function lintKindBackground(lintKindKey: string): string {
	return lintKindKey === UNKNOWN_LANGUAGE_KIND ? 'transparent' : `${lintKindColor(lintKindKey)}22`;
}

/** The shape of the underline: dotted sets a whole stretch apart from the findings. */
export function lintKindLineStyle(lintKindKey: string): 'solid' | 'dotted' {
	return lintKindKey === UNKNOWN_LANGUAGE_KIND ? 'dotted' : 'solid';
}
