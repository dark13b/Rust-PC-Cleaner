import React, { createContext, useContext, useEffect, useMemo, useState } from 'react';
import type { PageId } from './types';
import { en, type TranslationDict, type TranslationKey as BaseTranslationKey } from './locales/en';

const UNDO_STRINGS_EN = {
  'nav.undo': 'History & Undo',
  'undo.title': 'Operations Journal & Undo',
  'undo.subtitle': 'Append-only log of executed cleanup actions. Restore recycled items safely without overwriting existing files.',
  'undo.refresh': 'Refresh history',
  'undo.refreshing': 'Refreshing...',
  'undo.loadError': 'Could not load operations history',
  'undo.retry': 'Retry',
  'undo.emptyTitle': 'No cleanup operations recorded yet',
  'undo.emptyDesc': 'Every cleanup action you execute is appended to the local operations journal so recycled files can be restored here.',
  'undo.sessionsCount': '{count} session(s)',
  'undo.itemsCount': '{count} item(s)',
  'undo.restorableBadge': '{count} restorable',
  'undo.restoredBadge': '{count} restored',
  'undo.failedBadge': '{count} failed',
  'undo.restoreSession': 'Restore session',
  'undo.restoring': 'Restoring...',
  'undo.restoreItem': 'Restore',
  'undo.restoreItemAria': 'Restore {name} from Recycle Bin',
  'undo.restoreSessionAria': 'Restore all restorable items from session {id}',
  'undo.expandSessionAria': 'Toggle details for session {id}',
  'undo.alreadyRestored': 'Restored',
  'undo.restoredTo': 'Restored to:',
  'undo.renamedNotice': 'Renamed to avoid overwrite:',
  'undo.notRestorable': 'Not restorable',
  'undo.colPath': 'Original Path',
  'undo.colAction': 'Action',
  'undo.colSize': 'Size',
  'undo.colStatus': 'Status',
  'undo.colRestore': 'Undo',
  'undo.statusOk': 'Recycled',
  'undo.statusBlocked': 'Blocked',
  'undo.statusError': 'Failed',
  'undo.statusRestored': 'Restored',
  'undo.resultSuccess': 'Restored {restored} of {requested} item(s) safely.',
  'undo.resultPartial': 'Restored {restored} of {requested} item(s); {failed} could not be restored.',
  'undo.resultFailed': 'Restore failed: {error}',
  'undo.cmdBarTitle': 'Last cleanup can be undone',
  'undo.cmdBarMeta': '{count} recycled item(s) ({size}) ready to restore without overwriting existing files.',
  'undo.cmdUndoBtn': 'Undo last cleanup',
  'undo.cmdViewHistory': 'History & Undo',
  'undo.planLabel': 'Plan',
} as const;

const UNDO_STRINGS_AR: Record<keyof typeof UNDO_STRINGS_EN, string> = {
  'nav.undo': 'السجل والتراجع',
  'undo.title': 'سجل العمليات والتراجع',
  'undo.subtitle': 'سجل إلحاقي فقط لعمليات التنظيف المنفّذة. استعد العناصر المحذوفة إلى سلة المحذوفات بأمان دون استبدال الملفات الموجودة.',
  'undo.refresh': 'تحديث السجل',
  'undo.refreshing': 'جارٍ التحديث...',
  'undo.loadError': 'تعذّر تحميل سجل العمليات',
  'undo.retry': 'إعادة المحاولة',
  'undo.emptyTitle': 'لا توجد عمليات تنظيف مسجّلة بعد',
  'undo.emptyDesc': 'يتم تسجيل كل عملية تنظيف تنفّذها في سجل العمليات المحلي حتى تتمكن من استعادة الملفات من سلة المحذوفات هنا.',
  'undo.sessionsCount': '{count} جلسة',
  'undo.itemsCount': '{count} عنصر',
  'undo.restorableBadge': '{count} قابل للاستعادة',
  'undo.restoredBadge': 'تمت استعادة {count}',
  'undo.failedBadge': '{count} فشل',
  'undo.restoreSession': 'استعادة الجلسة',
  'undo.restoring': 'جارٍ الاستعادة...',
  'undo.restoreItem': 'استعادة',
  'undo.restoreItemAria': 'استعادة {name} من سلة المحذوفات',
  'undo.restoreSessionAria': 'استعادة جميع العناصر القابلة للاستعادة من الجلسة {id}',
  'undo.expandSessionAria': 'عرض أو إخفاء تفاصيل الجلسة {id}',
  'undo.alreadyRestored': 'تمت الاستعادة',
  'undo.restoredTo': 'تمت الاستعادة إلى:',
  'undo.renamedNotice': 'أُعيدت التسمية لتجنب الاستبدال:',
  'undo.notRestorable': 'غير قابل للاستعادة',
  'undo.colPath': 'المسار الأصلي',
  'undo.colAction': 'الإجراء',
  'undo.colSize': 'الحجم',
  'undo.colStatus': 'الحالة',
  'undo.colRestore': 'تراجع',
  'undo.statusOk': 'في السلة',
  'undo.statusBlocked': 'محظور',
  'undo.statusError': 'فشل',
  'undo.statusRestored': 'مستعاد',
  'undo.resultSuccess': 'تمت استعادة {restored} من أصل {requested} عنصر بأمان.',
  'undo.resultPartial': 'تمت استعادة {restored} من أصل {requested} عنصر؛ تعذّرت استعادة {failed}.',
  'undo.resultFailed': 'فشلت الاستعادة: {error}',
  'undo.cmdBarTitle': 'يمكن التراجع عن آخر عملية تنظيف',
  'undo.cmdBarMeta': '{count} عنصر في سلة المحذوفات ({size}) جاهز للاستعادة دون استبدال الملفات الموجودة.',
  'undo.cmdUndoBtn': 'التراجع عن آخر تنظيف',
  'undo.cmdViewHistory': 'السجل والتراجع',
  'undo.planLabel': 'الخطة',
};

const DIFF_STRINGS_EN = {
  'diff.title': 'What Grew?',
  'diff.subtitle': 'Top 20 folders by size growth compared against previous storage snapshots.',
  'diff.toggleAria': 'Select snapshot comparison baseline',
  'diff.baselineLastScan': 'Since last scan',
  'diff.baselineLastWeek': 'Since last week',
  'diff.refresh': 'Refresh',
  'diff.refreshAria': 'Refresh folder growth comparison',
  'diff.loading': 'Loading snapshot comparison...',
  'diff.loadError': 'Could not load snapshot growth diff.',
  'diff.retry': 'Retry',
  'diff.notEnoughTitle': 'Waiting for a second storage scan',
  'diff.notEnoughDesc': 'ATLAS saves a compact snapshot after each storage scan (keeping the last 12). Run another storage scan to see which folders grew.',
  'diff.snapshotsSaved': '{count} snapshot(s) saved',
  'diff.runScanBtn': 'Run storage scan',
  'diff.scanning': 'Scanning...',
  'diff.noGrowthTitle': 'No folder growth detected',
  'diff.noGrowthDesc': 'No folders increased in size between the selected baseline and the latest storage scan.',
  'diff.baselineMeta': 'Baseline: {time}',
  'diff.netDelta': 'Net change: {delta}',
  'diff.tableCaption': 'Top 20 folders by positive size growth',
  'diff.colFolder': 'Folder',
  'diff.colGrowth': 'Growth',
  'diff.colCurrentSize': 'Current Size',
  'diff.colActions': 'Actions',
  'diff.newBadge': 'New',
  'diff.previousSize': 'was {size}',
  'diff.inspectBtn': 'Inspect',
  'diff.inspectAria': 'Inspect folder {name}',
  'diff.cleanBtn': 'Clean',
  'diff.cleanAria': 'Plan safe cleanup for folder {name}',
  'diff.fallbackWeekNote': 'No snapshot is 7 days old yet; comparing against the oldest available snapshot.',
} as const;

const DIFF_STRINGS_AR: Record<keyof typeof DIFF_STRINGS_EN, string> = {
  'diff.title': 'ما الذي نما؟',
  'diff.subtitle': 'أكبر 20 مجلدًا من حيث زيادة الحجم مقارنةً بلقطات التخزين السابقة.',
  'diff.toggleAria': 'اختر نقطة الأساس لمقارنة اللقطات',
  'diff.baselineLastScan': 'منذ آخر فحص',
  'diff.baselineLastWeek': 'منذ الأسبوع الماضي',
  'diff.refresh': 'تحديث',
  'diff.refreshAria': 'تحديث مقارنة نمو المجلدات',
  'diff.loading': 'جارٍ تحميل مقارنة اللقطات...',
  'diff.loadError': 'تعذّر تحميل مقارنة نمو المجلدات.',
  'diff.retry': 'إعادة المحاولة',
  'diff.notEnoughTitle': 'بانتظار فحص تخزين ثانٍ',
  'diff.notEnoughDesc': 'يحفظ ATLAS لقطة مضغوطة بعد كل فحص تخزين (يحتفظ بآخر 12 لقطة). شغّل فحص تخزين آخر لمعرفة المجلدات التي ازداد حجمها.',
  'diff.snapshotsSaved': 'تم حفظ {count} لقطة',
  'diff.runScanBtn': 'تشغيل فحص التخزين',
  'diff.scanning': 'جارٍ الفحص...',
  'diff.noGrowthTitle': 'لم يتم رصد نمو في المجلدات',
  'diff.noGrowthDesc': 'لم يزد حجم أي مجلد بين نقطة الأساس المختارة وآخر فحص للتخزين.',
  'diff.baselineMeta': 'الأساس: {time}',
  'diff.netDelta': 'صافي التغيّر: {delta}',
  'diff.tableCaption': 'أكبر 20 مجلدًا حسب الزيادة الموجبة في الحجم',
  'diff.colFolder': 'المجلد',
  'diff.colGrowth': 'النمو',
  'diff.colCurrentSize': 'الحجم الحالي',
  'diff.colActions': 'الإجراءات',
  'diff.newBadge': 'جديد',
  'diff.previousSize': 'كان {size}',
  'diff.inspectBtn': 'فحص',
  'diff.inspectAria': 'فحص المجلد {name}',
  'diff.cleanBtn': 'تنظيف',
  'diff.cleanAria': 'تخطيط تنظيف آمن للمجلد {name}',
  'diff.fallbackWeekNote': 'لا توجد لقطة بعمر 7 أيام بعد؛ تتم المقارنة مع أقدم لقطة متاحة.',
};

export type UndoTranslationKey = keyof typeof UNDO_STRINGS_EN;
export type DiffTranslationKey = keyof typeof DIFF_STRINGS_EN;

const WS9_STRINGS_EN = {
  'ws9.bootTitle': 'Last Windows Boot Duration',
  'ws9.bootUnavailable': 'Unavailable',
  'ws9.bootTotal': 'Total boot',
  'ws9.bootMain': 'Main path',
  'ws9.bootPost': 'Post-boot',
  'ws9.bootReadOnlyNote': 'Read-only from Windows Diagnostics-Performance (Event 100)',
  'ws9.startupTitle': 'Startup Manager',
  'ws9.startupSub': 'Reversible toggles via StartupApproved\\Run (never deletes Run entries)',
  'ws9.startupRefresh': 'Refresh',
  'ws9.startupEmpty': 'No startup Run entries detected.',
  'ws9.startupEnabled': 'Enabled',
  'ws9.startupDisabled': 'Disabled',
  'ws9.startupToggleAria': 'Toggle startup entry {name}',
  'ws9.startupAdminBadge': 'Admin',
  'ws9.startupUndoBanner': 'Updated "{name}" ({state}). Recorded in operations journal.',
  'ws9.startupUndoBtn': 'Undo toggle',
  'ws9.startupUndoing': 'Reversing...',
  'ws9.impactHigh': 'High impact',
  'ws9.impactMedium': 'Medium impact',
  'ws9.impactLow': 'Low impact',
  'ws9.impactUnknown': 'Not measured',
  'ws9.colActions': 'Actions',
  'ws9.uninstallBtn': 'Uninstall',
  'ws9.uninstallAria': 'Launch native uninstaller for {name}',
  'ws9.leftoversBtn': 'Leftovers',
  'ws9.leftoversAria': 'Scan leftover files and registry keys for {name}',
  'ws9.scanOrphansBtn': 'Scan Orphaned Keys',
  'ws9.modalTitle': 'Uninstall & Leftovers Review',
  'ws9.modalOrphansTitle': 'Orphaned Uninstall Registry Keys',
  'ws9.modalClose': 'Close',
  'ws9.uninstallLaunched': 'Native uninstaller launched visibly for "{name}". After it finishes, click "Scan Leftovers" below.',
  'ws9.uninstallStrippedNote': 'Stripped silent flags so you can see the uninstaller:',
  'ws9.scanLeftoversBtn': 'Scan Leftovers',
  'ws9.scanning': 'Scanning...',
  'ws9.filesSectionTitle': 'Leftover Files & Folders',
  'ws9.filesSectionSub': 'Scanned in %APPDATA%, %LOCALAPPDATA%, and %ProgramData%. All deletions go through safety checks to the Recycle Bin.',
  'ws9.filesEmpty': 'No matching leftover files or folders found.',
  'ws9.blockedLabel': 'Blocked',
  'ws9.buildPlanBtn': 'Review Recycle Plan ({count})',
  'ws9.buildingPlan': 'Building plan...',
  'ws9.planReadyTitle': 'Server-Validated Recycle Plan Ready',
  'ws9.planReadySub': 'Plan {id}: {count} item(s) verified safe for Recycle Bin.',
  'ws9.confirmRecycleBtn': 'Confirm Move to Recycle Bin',
  'ws9.recycling': 'Moving to Recycle Bin...',
  'ws9.cancelPlanBtn': 'Cancel Plan',
  'ws9.recycleDone': 'Moved {moved} leftover item(s) to Recycle Bin ({failed} failed). Reversible from History & Undo.',
  'ws9.regSectionTitle': 'Uninstall Registry Keys (Reported Only)',
  'ws9.regSectionSub': 'Export a .reg backup before any opt-in removal. Only validated Uninstall subkeys are eligible.',
  'ws9.regEmpty': 'No matching or orphaned Uninstall registry keys found.',
  'ws9.regExportBtn': 'Export .reg Backup',
  'ws9.regExporting': 'Exporting...',
  'ws9.regExported': 'Saved .reg backup ({count} values) to:',
  'ws9.regDownloadBtn': 'Download .reg',
  'ws9.regRemoveOptIn': 'Remove key...',
  'ws9.regConfirmPrompt': 'Confirm opt-in removal of this Uninstall key? A .reg backup will be written to disk first.',
  'ws9.regConfirmBtn': 'Backup & Remove Key',
  'ws9.regRemoving': 'Backing up & removing...',
  'ws9.regRemoved': 'Removed "{key}". Backup saved at:',
  'ws9.cancel': 'Cancel',
} as const;

const WS9_STRINGS_AR: Record<keyof typeof WS9_STRINGS_EN, string> = {
  'ws9.bootTitle': 'مدة إقلاع ويندوز الأخيرة',
  'ws9.bootUnavailable': 'غير متاح',
  'ws9.bootTotal': 'الإقلاع الكلي',
  'ws9.bootMain': 'المسار الرئيسي',
  'ws9.bootPost': 'ما بعد الإقلاع',
  'ws9.bootReadOnlyNote': 'قراءة فقط من سجل Diagnostics-Performance (الحدث 100)',
  'ws9.startupTitle': 'مدير بدء التشغيل',
  'ws9.startupSub': 'تعطيل وتفعيل قابل للعكس عبر StartupApproved\\Run (دون حذف مفاتيح Run أبداً)',
  'ws9.startupRefresh': 'تحديث',
  'ws9.startupEmpty': 'لم يتم العثور على عناصر بدء تشغيل.',
  'ws9.startupEnabled': 'مفعّل',
  'ws9.startupDisabled': 'معطّل',
  'ws9.startupToggleAria': 'تبديل حالة بدء التشغيل لعنصر {name}',
  'ws9.startupAdminBadge': 'مسؤول',
  'ws9.startupUndoBanner': 'تم تحديث "{name}" ({state}) وتسجيله في سجل العمليات.',
  'ws9.startupUndoBtn': 'تراجع عن التبديل',
  'ws9.startupUndoing': 'جارٍ التراجع...',
  'ws9.impactHigh': 'تأثير مرتفع',
  'ws9.impactMedium': 'تأثير متوسط',
  'ws9.impactLow': 'تأثير منخفض',
  'ws9.impactUnknown': 'غير مقاس',
  'ws9.colActions': 'الإجراءات',
  'ws9.uninstallBtn': 'إلغاء التثبيت',
  'ws9.uninstallAria': 'تشغيل برنامج إلغاء التثبيت الأصلي لـ {name}',
  'ws9.leftoversBtn': 'البقايا',
  'ws9.leftoversAria': 'فحص الملفات ومفاتيح السجل المتبقية لـ {name}',
  'ws9.scanOrphansBtn': 'فحص المفاتيح اليتيمة',
  'ws9.modalTitle': 'إلغاء التثبيت ومراجعة البقايا',
  'ws9.modalOrphansTitle': 'مفاتيح إلغاء التثبيت اليتيمة في السجل',
  'ws9.modalClose': 'إغلاق',
  'ws9.uninstallLaunched': 'تم تشغيل برنامج إلغاء التثبيت الأصلي بشكل مرئي لـ "{name}". بعد الانتهاء اضغط "فحص البقايا" أدناه.',
  'ws9.uninstallStrippedNote': 'تمت إزالة خيارات التشغيل الصامت لضمان رؤية نافذة الإزالة:',
  'ws9.scanLeftoversBtn': 'فحص البقايا',
  'ws9.scanning': 'جارٍ الفحص...',
  'ws9.filesSectionTitle': 'الملفات والمجلدات المتبقية',
  'ws9.filesSectionSub': 'تم الفحص في %APPDATA% و%LOCALAPPDATA% و%ProgramData%. جميع عمليات النقل تمر بفحوصات الأمان إلى سلة المحذوفات.',
  'ws9.filesEmpty': 'لم يتم العثور على ملفات أو مجلدات متبقية مطابقة.',
  'ws9.blockedLabel': 'محظور',
  'ws9.buildPlanBtn': 'مراجعة خطة النقل للسلة ({count})',
  'ws9.buildingPlan': 'جارٍ إنشاء الخطة...',
  'ws9.planReadyTitle': 'خطة سلة المحذوفات المعتمدة من الخادم جاهزة',
  'ws9.planReadySub': 'الخطة {id}: تم التحقق من أمان {count} عنصر للنقل إلى سلة المحذوفات.',
  'ws9.confirmRecycleBtn': 'تأكيد النقل إلى سلة المحذوفات',
  'ws9.recycling': 'جارٍ النقل إلى سلة المحذوفات...',
  'ws9.cancelPlanBtn': 'إلغاء الخطة',
  'ws9.recycleDone': 'تم نقل {moved} عنصر متبقٍ إلى سلة المحذوفات ({failed} فشل). قابل للاستعادة من السجل والتراجع.',
  'ws9.regSectionTitle': 'مفاتيح إلغاء التثبيت في السجل (للعرض فقط)',
  'ws9.regSectionSub': 'صدّر نسخة احتياطية .reg قبل أي إزالة اختيارية. تقتصر الإزالة على مفاتيح Uninstall المعتمدة فقط.',
  'ws9.regEmpty': 'لم يتم العثور على مفاتيح Uninstall متبقية أو يتيمة.',
  'ws9.regExportBtn': 'تصدير نسخة .reg',
  'ws9.regExporting': 'جارٍ التصدير...',
  'ws9.regExported': 'تم حفظ النسخة الاحتياطية .reg ({count} قيمة) في:',
  'ws9.regDownloadBtn': 'تنزيل .reg',
  'ws9.regRemoveOptIn': 'إزالة المفتاح...',
  'ws9.regConfirmPrompt': 'هل تؤكد الإزالة الاختيارية لمفتاح إلغاء التثبيت هذا؟ سيتم حفظ نسخة احتياطية .reg على القرص أولاً.',
  'ws9.regConfirmBtn': 'نسخ احتياطي ثم إزالة',
  'ws9.regRemoving': 'جارٍ النسخ الاحتياطي والإزالة...',
  'ws9.regRemoved': 'تمت إزالة "{key}". تم حفظ النسخة الاحتياطية في:',
  'ws9.cancel': 'إلغاء',
};

export type Ws9TranslationKey = keyof typeof WS9_STRINGS_EN;
export type TranslationKey =
  | BaseTranslationKey
  | UndoTranslationKey
  | Ws9TranslationKey
  | DiffTranslationKey;

export type Lang = 'en' | 'ar' | 'de' | 'es' | 'zh' | 'tr' | 'ja' | 'ko';
export type { TranslationDict };

export interface LanguageMeta {
  code: Lang;
  nativeName: string;
  englishName: string;
  dir: 'ltr' | 'rtl';
}

export const SUPPORTED_LANGUAGES: readonly LanguageMeta[] = [
  { code: 'en', nativeName: 'English', englishName: 'English', dir: 'ltr' },
  { code: 'ar', nativeName: 'العربية', englishName: 'Arabic', dir: 'rtl' },
  { code: 'de', nativeName: 'Deutsch', englishName: 'German', dir: 'ltr' },
  { code: 'es', nativeName: 'Español', englishName: 'Spanish', dir: 'ltr' },
  { code: 'zh', nativeName: '中文', englishName: 'Simplified Chinese', dir: 'ltr' },
  { code: 'tr', nativeName: 'Türkçe', englishName: 'Turkish', dir: 'ltr' },
  { code: 'ja', nativeName: '日本語', englishName: 'Japanese', dir: 'ltr' },
  { code: 'ko', nativeName: '한국어', englishName: 'Korean', dir: 'ltr' },
] as const;

export const LANG_STORAGE_KEY = 'atlas_lang';

export const TRANSLATIONS: Partial<Record<Lang, Partial<TranslationDict>>> = {
  en,
};

const LOCALE_LOADERS: Record<Exclude<Lang, 'en'>, () => Promise<Partial<TranslationDict>>> = {
  ar: () => import('./locales/ar').then((m) => m.ar),
  de: () => import('./locales/de').then((m) => m.de),
  es: () => import('./locales/es').then((m) => m.es),
  zh: () => import('./locales/zh').then((m) => m.zh),
  tr: () => import('./locales/tr').then((m) => m.tr),
  ja: () => import('./locales/ja').then((m) => m.ja),
  ko: () => import('./locales/ko').then((m) => m.ko),
};

const pendingLocaleLoads: Partial<Record<Lang, Promise<Partial<TranslationDict>>>> = {};

export async function loadLocale(lang: Lang): Promise<Partial<TranslationDict>> {
  if (TRANSLATIONS[lang]) return TRANSLATIONS[lang]!;
  if (lang === 'en') return en;
  if (!pendingLocaleLoads[lang]) {
    pendingLocaleLoads[lang] = LOCALE_LOADERS[lang]()
      .then((dict) => {
        TRANSLATIONS[lang] = dict;
        return dict;
      })
      .finally(() => {
        delete pendingLocaleLoads[lang];
      });
  }
  return pendingLocaleLoads[lang]!;
}

export function isValidLang(value: string | null | undefined): value is Lang {
  return !!value && SUPPORTED_LANGUAGES.some((l) => l.code === value);
}

export function getLanguageMeta(lang: Lang): LanguageMeta {
  return SUPPORTED_LANGUAGES.find((l) => l.code === lang) || SUPPORTED_LANGUAGES[0];
}

export function getInitialLang(): Lang {
  try {
    const saved = localStorage.getItem(LANG_STORAGE_KEY);
    if (isValidLang(saved)) return saved;
  } catch {
    // ignore storage errors
  }
  return 'en';
}

export function translate(
  lang: Lang,
  key: TranslationKey,
  params?: Record<string, string | number>
): string {
  let text: string;
  if (key in UNDO_STRINGS_EN) {
    const uKey = key as UndoTranslationKey;
    text = lang === 'ar' ? UNDO_STRINGS_AR[uKey] : UNDO_STRINGS_EN[uKey];
  } else if (key in WS9_STRINGS_EN) {
    const wKey = key as Ws9TranslationKey;
    text = lang === 'ar' ? WS9_STRINGS_AR[wKey] : WS9_STRINGS_EN[wKey];
  } else if (key in DIFF_STRINGS_EN) {
    const dKey = key as DiffTranslationKey;
    text = lang === 'ar' ? DIFF_STRINGS_AR[dKey] : DIFF_STRINGS_EN[dKey];
  } else {
    const bKey = key as BaseTranslationKey;
    const dict = TRANSLATIONS[lang] || en;
    text = dict[bKey] ?? en[bKey] ?? key;
  }
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.replace(new RegExp(`\\{${k}\\}`, 'g'), () => String(v));
    }
  }
  return text;
}

export const PAGE_GROUPS: Record<PageId, TranslationKey> = {
  command: 'navGroup.overview',
  storage: 'navGroup.storage',
  files: 'navGroup.storage',
  duplicates: 'navGroup.storage',
  forgotten: 'navGroup.storage',
  projects: 'navGroup.dev',
  git: 'navGroup.dev',
  worktrees: 'navGroup.dev',
  ai_workspaces: 'navGroup.dev',
  applications: 'navGroup.system',
  hardware: 'navGroup.system',
  os_health: 'navGroup.system',
  performance: 'navGroup.system',
  security: 'navGroup.system',
  cleanup: 'navGroup.action',
  cleaners: 'navGroup.action',
  tools: 'navGroup.action',
  history: 'navGroup.action',
  undo: 'navGroup.action',
  settings: 'navGroup.action',
};

export function getNavLabel(lang: Lang, page: PageId): string {
  return translate(lang, `nav.${page}` as TranslationKey);
}

export function getNavGroupLabel(lang: Lang, page: PageId): string {
  return translate(lang, PAGE_GROUPS[page]);
}

const SECTION_PRESET_KEYS: Record<PageId, TranslationKey[]> = {
  command: ['preset.command.0', 'preset.command.1'],
  storage: ['preset.storage.0', 'preset.storage.1'],
  files: ['preset.files.0', 'preset.files.1'],
  duplicates: ['preset.duplicates.0', 'preset.duplicates.1', 'preset.duplicates.2'],
  forgotten: ['preset.forgotten.0', 'preset.forgotten.1'],
  projects: ['preset.projects.0', 'preset.projects.1'],
  git: ['preset.git.0', 'preset.git.1'],
  worktrees: ['preset.worktrees.0', 'preset.worktrees.1'],
  ai_workspaces: ['preset.ai_workspaces.0', 'preset.ai_workspaces.1'],
  applications: ['preset.applications.0', 'preset.applications.1'],
  hardware: ['preset.hardware.0', 'preset.hardware.1'],
  os_health: ['preset.os_health.0', 'preset.os_health.1'],
  performance: ['preset.performance.0', 'preset.performance.1'],
  security: ['preset.security.0', 'preset.security.1'],
  cleanup: ['preset.cleanup.0', 'preset.cleanup.1'],
  cleaners: ['preset.cleaners.0', 'preset.cleaners.1'],
  tools: ['preset.tools.0', 'preset.tools.1'],
  history: ['preset.history.0', 'preset.history.1'],
  undo: ['preset.history.0', 'preset.history.1'],
  settings: ['preset.settings.0', 'preset.settings.1'],
};

export function getSectionPresets(lang: Lang, page: PageId): string[] {
  return (SECTION_PRESET_KEYS[page] || []).map((k) => translate(lang, k));
}

export const TRANSLATION_KEY_COUNT =
  Object.keys(en).length +
  Object.keys(UNDO_STRINGS_EN).length +
  Object.keys(DIFF_STRINGS_EN).length +
  Object.keys(WS9_STRINGS_EN).length;

/* ==================== REACT CONTEXT ==================== */
interface I18nContextValue {
  lang: Lang;
  dir: 'ltr' | 'rtl';
  meta: LanguageMeta;
  setLang: (next: Lang) => void;
  t: (key: TranslationKey, params?: Record<string, string | number>) => string;
}

const I18nContext = createContext<I18nContextValue>({
  lang: 'en',
  dir: 'ltr',
  meta: SUPPORTED_LANGUAGES[0],
  setLang: () => {},
  t: (key, params) => translate('en', key, params),
});

export function I18nProvider({ children }: { children: React.ReactNode }) {
  const [lang, setLangState] = useState<Lang>(getInitialLang);
  const [localeRevision, setLocaleRevision] = useState(0);
  const meta = getLanguageMeta(lang);

  const setLang = (next: Lang) => {
    setLangState(next);
    try {
      localStorage.setItem(LANG_STORAGE_KEY, next);
    } catch {
      // ignore storage errors
    }
    if (next !== 'en' && !TRANSLATIONS[next]) {
      void loadLocale(next).then(() => setLocaleRevision((r) => r + 1));
    }
  };

  useEffect(() => {
    document.documentElement.dir = meta.dir;
    document.documentElement.lang = meta.code;
  }, [meta.dir, meta.code]);

  useEffect(() => {
    let active = true;
    if (lang !== 'en' && !TRANSLATIONS[lang]) {
      void loadLocale(lang).then(() => {
        if (active) setLocaleRevision((r) => r + 1);
      });
    }
    return () => {
      active = false;
    };
  }, [lang]);

  const value = useMemo<I18nContextValue>(
    () => ({
      lang,
      dir: meta.dir,
      meta,
      setLang,
      t: (key, params) => translate(lang, key, params),
    }),
    [lang, meta, localeRevision]
  );

  return React.createElement(I18nContext.Provider, { value }, children);
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
