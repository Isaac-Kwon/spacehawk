//! Every text of the interface in Korean and English, and the forms of numbers.
//!
//! [`t`] gives a text as it is; [`fill`] also puts values in the places marked `{0}`,
//! `{1}` and so on.

use hawk_model::NodeFlags;
use hawk_model::format::{filetime_utc, human_bytes};
use hawk_model::zone::TimeZone;

use super::zone;

/// A language of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    /// Korean.
    Ko,
    /// English.
    En,
}

impl Lang {
    /// The first language of the Windows settings that the application speaks, otherwise
    /// English. Asks Windows, so call it once at the start.
    pub(crate) fn system() -> Self {
        // On its own thread, because the call may set up COM, and the interface must be
        // free to choose the COM mode of the main thread.
        let languages = std::thread::spawn(hawk_platform::winrt::preferred_languages);
        match languages.join() {
            Ok(Ok(tags)) => Self::choose(&tags),
            _ => Self::En,
        }
    }

    /// The language to use for a list of language tags such as `ko-KR`, best first.
    pub(crate) fn choose(tags: &[String]) -> Self {
        tags.iter()
            .find_map(|tag| Self::from_tag(tag))
            .unwrap_or(Self::En)
    }

    /// The language of a tag such as `ko` or `en-US`.
    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        let language = tag.split(['-', '_']).next()?;
        if language.eq_ignore_ascii_case("ko") {
            Some(Self::Ko)
        } else if language.eq_ignore_ascii_case("en") {
            Some(Self::En)
        } else {
            None
        }
    }

    /// The tag stored in the settings.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Ko => "ko",
            Self::En => "en",
        }
    }
}

macro_rules! texts {
    ($($name:ident: $korean:literal, $english:literal;)*) => {
        /// A text of the interface. The variants are documented by their English form.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Text {
            $(#[doc = $english] $name,)*
        }

        impl Text {
            /// Every text.
            #[cfg(test)]
            pub(crate) const ALL: &'static [Self] = &[$(Self::$name,)*];

            fn korean(self) -> &'static str {
                match self { $(Self::$name => $korean,)* }
            }

            fn english(self) -> &'static str {
                match self { $(Self::$name => $english,)* }
            }
        }
    };
}

texts! {
    // General
    AppName: "spacehawk", "spacehawk";
    Cancel: "취소", "Cancel";
    Close: "닫기", "Close";
    DoNotShowAgain: "다시 표시 안 함", "Don't show this again";

    // Top bar
    Target: "검사 대상", "Target";
    TargetHint: "드라이브(C: D:) 또는 폴더 경로", "Drives (C: D:) or a folder path";
    TargetInvalid: "드라이브나 폴더의 전체 경로를 입력하세요. 예: C: 또는 C:\\Users",
        "Enter a drive or the full path of a folder, such as C: or C:\\Users.";
    ChooseTarget: "검사할 대상 선택", "Choose what to scan";
    ChooseDrives: "드라이브 선택", "Choose drives";
    ChooseFolder: "폴더 지정", "Choose a folder";
    RecentTargets: "최근 대상", "Recent";
    NoDrives: "드라이브를 찾을 수 없습니다.", "No drives were found.";
    DriveFree: "{1} 중 {0} 사용 가능", "{0} free of {1}";
    Scan: "검사", "Scan";
    CancelScan: "검사 취소", "Cancel scan";
    RefreshAll: "모두 새로 고침", "Refresh all";
    RefreshSelected: "선택한 폴더 새로 고침", "Refresh selected folder";
    Settings: "설정", "Settings";
    More: "더 보기", "More";

    // Menus and actions
    ShowInExplorer: "파일 탐색기에서 보기", "Show in File Explorer";
    CopyPath: "경로 복사", "Copy path";
    OpenTerminal: "터미널에서 열기", "Open in Terminal";
    MoveToRecycleBin: "휴지통으로 이동", "Move to Recycle Bin";
    DeletePermanently: "영구 삭제", "Delete permanently";
    ZoomIn: "확대", "Zoom in";
    ZoomOut: "축소", "Zoom out";
    ZoomReset: "전체 보기", "Show everything";
    ClearHighlight: "강조 해제", "Clear highlight";
    ClearHighlightOf: "{0} 강조 해제", "Clear highlight of {0}";
    ShowFreeSpace: "여유 공간 표시", "Show free space";
    ShowUnexplained: "확인되지 않은 공간 표시", "Show unexplained space";
    ExportCsv: "CSV로 내보내기", "Export as CSV";
    ExportJson: "JSON으로 내보내기", "Export as JSON";

    // Panels
    FolderTree: "폴더", "Folders";
    Extensions: "확장자", "Extensions";
    LargeFiles: "큰 파일", "Large files";
    Hints: "정리 힌트", "Cleanup hints";
    CleanupTab: "정리", "Clean up";
    Basket: "바구니", "Basket";
    AddToBasket: "바구니에 담기", "Add to basket";
    Changes: "변화", "Changes";
    Reconciliation: "사용 공간 분석", "Used space";
    Treemap: "트리맵", "Treemap";
    TreemapFailed: "트리맵을 그릴 수 없습니다.", "The treemap cannot be drawn.";
    TreemapSmallItems: "작은 항목 수", "Small items";
    TreemapFolderItself: "폴더 자체가 쓰는 공간", "Used by the folder itself";
    TreemapSpaceHelp: "여유 공간과 확인되지 않은 공간은 드라이브 전체를 검사했을 때만 트리맵에 표시할 수 있습니다.",
        "The treemap can show free and unexplained space only after a whole drive has been scanned.";
    TreemapHelp: "사각형의 넓이는 파일의 디스크 할당 크기입니다. 같은 내용을 폴더 목록과 큰 파일 목록에서도 볼 수 있습니다.",
        "The area of each rectangle is the size on disk of a file. The folder and large file lists show the same items.";

    // Columns
    ColumnName: "이름", "Name";
    ColumnPercent: "비율", "Percent";
    ColumnAllocated: "할당 크기", "Size on disk";
    ColumnLogical: "크기", "Size";
    ColumnFiles: "파일 수", "Files";
    ColumnModified: "수정일", "Modified";
    ColumnExtension: "확장자", "Extension";
    ColumnPath: "경로", "Path";
    NoExtension: "(확장자 없음)", "(no extension)";
    SortedAscending: "오름차순", "sorted ascending";
    SortedDescending: "내림차순", "sorted descending";

    // Marks on entries
    MarkOnlineOnly: "온라인 전용", "Online-only";
    MarkLink: "링크", "Link";
    MarkUnreadable: "읽을 수 없음", "Unreadable";
    MarkSparse: "스파스", "Sparse";
    MarkCompressed: "압축됨", "Compressed";

    // Filter
    Filter: "필터", "Filter";
    FilterName: "이름에 포함", "Name contains";
    FilterExtension: "확장자", "Extension";
    FilterMinSize: "최소 크기", "Minimum size";
    FilterMaxSize: "최대 크기", "Maximum size";
    FilterAfter: "이 날짜부터", "Modified from";
    FilterBefore: "이 날짜까지", "Modified until";
    FilterSizeHint: "예: 100 MiB", "For example 100 MiB";
    FilterDateHint: "예: 2025-01-01", "For example 2025-01-01";
    FilterBadSize: "크기를 인식할 수 없습니다. 예: 100 MiB", "Not a size. Example: 100 MiB";
    FilterBadDate: "날짜를 인식할 수 없습니다. 예: 2025-01-01", "Not a date. Example: 2025-01-01";
    ClearFilter: "필터 지우기", "Clear filter";
    NoMatches: "조건에 맞는 파일이 없습니다.", "No files match the filter.";

    // Scan status
    Welcome: "검사할 드라이브나 폴더를 선택하세요.", "Choose a drive or folder to scan.";
    CheckingAccess: "드라이브를 확인하는 중...", "Checking the drive...";
    Scanning: "검사 중... 파일 {0}개, 폴더 {1}개, {2}", "Scanning... {0} files, {1} folders, {2}";
    ScanningPercent: "검사 중({0})... 파일 {1}개, {2}", "Scanning ({0})... {1} files, {2}";
    ScanningPart: "{1}개 중 {0}번째 드라이브: {2}", "Drive {0} of {1}: {2}";
    RefreshingFolder: "{0} 새로 고치는 중...", "Refreshing {0}...";
    Cancelling: "취소하는 중...", "Cancelling...";
    ScanDone: "검사 완료({0}초)", "Scan finished ({0} s)";
    ScanCancelled: "검사를 취소했습니다. 결과가 완전하지 않습니다.", "The scan was cancelled. The results are incomplete.";
    RefreshCancelled: "새로 고침을 취소했습니다. 이전 결과를 표시합니다.", "The refresh was cancelled. The earlier results are shown.";
    ScanFailed: "검사하지 못했습니다.", "The scan failed.";
    PartFailed: "{0}을(를) 검사하지 못했습니다.", "{0} could not be scanned.";
    PartialResults: "검사가 끝나지 않아 일부 결과만 표시됩니다.", "Partial results; the scan is still running.";
    ExactSizes: "정확한 크기(MFT)", "Exact sizes (MFT)";
    EstimatedSizes: "추정 크기", "Estimated sizes";
    MixedSizes: "일부 크기는 추정치", "Some sizes are estimated";
    EstimatedHelp: "이 검사는 할당 크기를 추정하고 하드 링크를 중복 계산합니다. 관리자 권한으로 NTFS 드라이브 전체를 검사하면 정확한 값을 얻을 수 있습니다.",
        "This kind of scan estimates sizes on disk and counts hard links more than once. Scanning a whole NTFS drive with administrator rights gives exact values.";
    FellBack: "MFT를 읽을 수 없어 폴더를 하나씩 검사했습니다.", "The MFT could not be read, so the folders were scanned one by one.";
    SkippedFolders: "건너뛴 폴더 {0}개", "Skipped folders: {0}";
    UnreadEntries: "읽지 못한 항목 {0}개", "Unreadable entries: {0}";
    SkippedTitle: "건너뛴 폴더", "Skipped folders";
    SkippedHelp: "이 폴더의 내용은 합계에 포함되지 않았습니다.", "The contents of these folders are not included in the totals.";
    SkippedDenied: "액세스 거부됨", "Access denied";
    WaitForScan: "검사가 끝난 뒤에 다시 시도하세요.", "Try again when the scan has finished.";

    // Administrator rights
    AdminTitle: "관리자 권한으로 더 빠르고 정확하게", "Faster and exact with administrator rights";
    AdminBody: "관리자 권한이 있으면 드라이브의 파일 목록(MFT)을 직접 읽어 훨씬 빠르게 검사하고 정확한 크기를 표시합니다. 지금은 관리자 권한이 없습니다.",
        "With administrator rights, spacehawk reads the drive's file table (MFT) directly, which is much faster and gives exact sizes. It is now running without them.";
    AdminSteps: "관리자 권한으로 검사하려면 이 앱을 닫고 spacehawk를 마우스 오른쪽 단추로 클릭한 다음 [관리자 권한으로 실행]을 선택하세요.",
        "To use them, close the app, right-click spacehawk and choose \"Run as administrator\".";
    AdminContinue: "권한 없이 계속", "Continue without";
    CloseApp: "앱 닫기", "Close the app";

    // Deleting
    RecycleTitle: "휴지통으로 이동", "Move to Recycle Bin";
    RecycleQuestion: "다음 항목을 휴지통으로 이동하시겠습니까?", "Move these items to the Recycle Bin?";
    RecycleNote: "휴지통을 비울 때까지 디스크 공간은 늘어나지 않습니다.", "This frees no space until you empty the Recycle Bin.";
    PermanentTitle: "영구 삭제", "Delete permanently";
    PermanentQuestion: "다음 항목을 영구적으로 삭제하시겠습니까?", "Permanently delete these items?";
    PermanentWarning: "영구 삭제한 항목은 복원할 수 없습니다.", "Permanently deleted items cannot be restored.";
    DeleteSummary: "항목 {0}개, 파일 {1}개, 디스크 할당 크기 {2}", "Items: {0}, files: {1}, size on disk: {2}";
    DeleteRefusedList: "삭제할 수 없는 항목", "Items that cannot be deleted";
    NothingToDelete: "삭제할 수 있는 항목이 없습니다.", "None of the items can be deleted.";
    CannotDeleteRoot: "검사한 대상 자체는 삭제할 수 없습니다. 그 안의 항목을 선택하세요.", "The scanned drive or folder itself cannot be deleted. Select something inside it.";
    Deleting: "삭제하는 중... {1}개 중 {0}개", "Deleting... {0} of {1}";
    Recycling: "휴지통으로 이동하는 중... {1}개 중 {0}개", "Moving to the Recycle Bin... {0} of {1}";
    RecycleDone: "항목 {0}개를 휴지통으로 이동했습니다.", "Items moved to the Recycle Bin: {0}";
    PermanentDone: "항목 {0}개를 영구 삭제했습니다.", "Items permanently deleted: {0}";
    DeleteResultTitle: "삭제 결과", "Deletion results";
    DeleteSomeFailed: "삭제하지 못한 항목이 있습니다.", "Some items were not deleted.";
    DeleteSomeLost: "휴지통에서 확인되지 않는 항목이 있습니다. 영구 삭제되었을 수 있습니다.", "Some items are gone but not in the Recycle Bin. They may have been permanently deleted.";
    DeleteUncertain: "삭제가 중간에 멈췄습니다. 새로 고쳐서 현재 상태를 확인하세요.", "Deleting stopped unexpectedly. Refresh to see the current state.";

    // Refusals and outcomes
    RefusedDriveRoot: "드라이브의 최상위 폴더입니다.", "It is the root of a drive.";
    RefusedSystem: "Windows나 프로그램이 사용하는 시스템 항목입니다.", "It is a system item used by Windows or programs.";
    RefusedProfile: "사용자 프로필 폴더입니다.", "It is a user profile folder.";
    RefusedAppData: "앱 데이터 폴더에서는 Windows가 휴지통을 거치지 않고 바로 삭제하므로 휴지통으로 이동할 수 없습니다.",
        "Windows deletes files in the application data folders without using the Recycle Bin, so they cannot be moved there.";
    RefusedNoRecycleBin: "이 드라이브에서는 휴지통을 사용할 수 없습니다.", "The Recycle Bin is not available for this drive.";
    RefusedBadPath: "지원하지 않는 경로입니다.", "The path is not supported.";
    RefusedChanged: "검사한 뒤에 변경되었습니다. 새로 고친 다음 다시 시도하세요.", "It has changed since the scan. Refresh and try again.";
    RefusedMissing: "더 이상 존재하지 않습니다.", "It no longer exists.";
    RefusedDuplicate: "선택한 다른 항목에 포함되어 있습니다.", "It is inside another selected item.";
    RefusedUnknownSystem: "Windows 폴더의 위치를 확인할 수 없어 삭제하지 않습니다.", "Nothing is deleted because the location of the Windows folders is not known.";
    RefusedNetwork: "네트워크 위치에서는 삭제할 수 없습니다.", "Items on a network location cannot be deleted.";
    RefusedTooLong: "경로가 너무 깁니다.", "The path is too long.";
    RefusedLink: "링크는 삭제할 수 없습니다.", "Links cannot be deleted.";
    RefusedContainsLink: "폴더 안에 다른 위치를 가리키는 링크가 있습니다.", "The folder contains a link to another place.";
    RefusedLinkAbove: "상위 폴더 중 하나가 링크입니다.", "A folder above it is a link.";
    RefusedOnlineOnly: "온라인 전용 파일입니다. 여기서 삭제하면 온라인에 있는 원본도 삭제됩니다.", "It is online-only. Deleting it here would also delete it online.";
    RefusedUnknown: "검사에서 내용을 모두 읽지 못해 삭제하지 않습니다.", "The scan could not read all about it, so it is not deleted.";
    RefusedBinTooSmall: "휴지통에 넣기에는 너무 큽니다.", "It is too large for the Recycle Bin.";
    RefusedNoRoom: "여유 공간이 부족하여 휴지통에 들어가는지 확인할 수 없습니다.", "There is too little free space to test whether it fits in the Recycle Bin.";
    RefusedOther: "안전하게 삭제할 수 있는지 확인할 수 없습니다.", "It could not be confirmed that deleting it is safe.";
    OutcomeRecycled: "휴지통으로 이동함", "Moved to the Recycle Bin";
    OutcomeDeleted: "영구 삭제함", "Permanently deleted";
    OutcomeFailed: "삭제하지 못함", "Not deleted";
    OutcomeCancelled: "취소됨", "Cancelled";
    OutcomeStopped: "앞의 항목에서 문제가 생겨 삭제하지 않음", "Not deleted, because of a problem with an earlier item";
    OutcomeNotRecycled: "휴지통에서 확인되지 않습니다. 영구 삭제되었을 수 있습니다.", "It is not in the Recycle Bin and may have been permanently deleted.";
    OutcomePartly: "일부만 삭제됨", "Only partly deleted";

    // Reconciliation
    Capacity: "전체 용량", "Capacity";
    UsedSpace: "사용 중인 공간", "Used space";
    FreeSpace: "여유 공간", "Free space";
    Unexplained: "확인되지 않은 공간", "Unexplained space";
    LineScannedFiles: "검사한 파일", "Scanned files";
    LineNtfsMetadata: "NTFS 메타데이터", "NTFS metadata";
    LineAccessDenied: "액세스가 거부된 폴더", "Access denied";
    LineShadowCopies: "섀도 복사본", "Shadow copies";
    Measured: "측정값", "Measured";
    EstimatedValue: "추정치", "Estimated";
    Unidentified: "확인 불가", "Unidentified";
    ReconcileSummary: "사용 {0} = 검사한 파일 {1} + 기타 {2}", "Used {0} = scanned files {1} + other {2}";
    ReconcileStale: "변경 사항이 있어 새로 고치기 전까지 정확하지 않습니다.", "Something has changed since; refresh for current values.";
    ReconcileFailed: "드라이브의 사용량을 확인하지 못했습니다.", "The usage of the drive could not be read.";
    ReconcileNegative: "검사 합계가 Windows가 보고한 사용량보다 큽니다. 하드 링크가 중복 계산되었거나 검사 중에 파일이 변경되었을 수 있습니다.",
        "The scan found more than Windows reports as used. Hard links may have been counted more than once, or files changed during the scan.";

    // Cleanup hints
    HintsHelp: "공간을 많이 차지하기 쉬운 항목입니다. 설명만 제공하며 자동으로 삭제하지 않습니다.", "Items that often take a lot of space. This only explains; nothing is deleted automatically.";
    NoHints: "표시할 힌트가 없습니다.", "There are no hints.";
    HintVirtualDisk: "가상 디스크(WSL, Docker, 가상 머신)", "Virtual disks (WSL, Docker, virtual machines)";
    HintVirtualDiskHelp: "파일을 삭제하지 마세요. 안에 있는 모든 데이터가 사라집니다. 가상 디스크를 사용하는 시스템 안에서 필요 없는 파일을 지우고(Docker는 이미지와 볼륨 정리) 시스템을 종료한 다음 디스크를 압축하세요. 파일은 저절로 작아지지 않습니다.",
        "Do not delete the file: everything inside it would be lost. Delete what you no longer need inside the system that uses the disk (for Docker, prune images and volumes), shut that system down, and then compact the disk. The file does not shrink by itself.";
    HintNodeModules: "node_modules 폴더", "node_modules folders";
    HintNodeModulesHelp: "JavaScript 프로젝트에 설치된 패키지입니다. 네트워크에 연결되어 있으면 package.json으로 다시 설치할 수 있습니다. 더 이상 작업하지 않는 프로젝트의 폴더부터 살펴보세요. 하드 링크로 공유된 파일은 마지막 링크까지 삭제해야 공간이 늘어납니다.",
        "Packages installed for JavaScript projects. They can be installed again from package.json, which needs a network connection. Look first at projects you no longer work on. Files shared by hard links free space only when the last link is gone.";
    HintRustTarget: "Rust 빌드 결과", "Rust build output";
    HintRustTargetHelp: "프로젝트에서 cargo clean을 실행하면 지워지고 다음 빌드 때 다시 만들어집니다. 보관할 프로그램은 먼저 복사해 두세요.",
        "\"cargo clean\" in the project removes it, and the next build creates it again. Copy any program you want to keep first.";
    HintPackageCache: "패키지 캐시", "Package caches";
    HintPackageCacheHelp: "패키지 관리자가 내려받아 둔 파일이며 필요하면 다시 내려받습니다. 다른 폴더와 공유될 수 있으니 패키지 관리자의 정리 명령을 사용하세요. 이 컴퓨터에만 있는 패키지가 없는지 먼저 확인하세요.",
        "Downloads kept by package managers, fetched again when needed. Use the package manager's own cleanup command, because other folders may share these files. Check first for packages that exist only on this computer.";
    HintRecycleBin: "휴지통", "Recycle Bin";
    HintRecycleBinHelp: "이미 삭제한 파일입니다. Windows에서 휴지통을 비우면 공간이 늘어나며, 비운 뒤에는 복원할 수 없습니다.",
        "Files that were already deleted. Emptying the Recycle Bin in Windows frees the space; the files can then no longer be restored.";
    HintInstaller: "설치 파일과 임시 파일", "Installer leftovers and temporary files";
    HintInstallerHelp: "임시 파일, 내려받은 설치 파일, Windows와 설치 프로그램이 남긴 파일입니다. Windows 폴더는 저장소 설정이나 디스크 정리로 정리하세요. 설치 관리자 캐시를 직접 지우면 프로그램을 복구, 업데이트하거나 제거하지 못할 수 있습니다.",
        "Temporary files, downloaded installers and files left by Windows and setup programs. Use Storage settings or Disk Cleanup for the Windows folders. Removing installer caches by hand can break repairing, updating or uninstalling programs.";
    HintSummary: "{0}개, {1}", "{0} found, {1}";

    // Export
    ExportTitle: "내보내기", "Export";
    ExportPath: "저장할 파일", "Save to";
    ExportButton: "내보내기", "Export";
    ExportRunning: "내보내는 중...", "Exporting...";
    ExportDone: "내보냈습니다: {0}", "Exported to {0}";
    ExportFailed: "내보내지 못했습니다.", "The export failed.";
    ExportExists: "같은 이름의 파일이 이미 있습니다. 다른 이름을 입력하세요.", "A file with this name already exists. Enter another name.";
    ExportNeedsPath: "파일의 전체 경로를 입력하세요.", "Enter the full path of the file.";

    // app-localtime
    // Shown instead of the texts without `Utc` when the time zone is not known; see `t`.
    ColumnModifiedUtc: "수정일(UTC)", "Modified (UTC)";
    ColumnNewestUtc: "마지막 수정일(UTC)", "Last modified (UTC)";
    ColumnTakenUtc: "저장 시각(UTC)", "Taken (UTC)";
    ExportUtc: "다른 프로그램에서도 쓸 수 있도록 파일 안의 날짜와 시각은 UTC로 저장합니다.",
        "Dates and times inside the file are in UTC, so that other programs can rely on them.";

    // Settings
    Language: "언어", "Language";
    LanguageSystem: "Windows 설정 사용", "Use the Windows setting";
    LanguageKorean: "한국어", "한국어";
    LanguageEnglish: "English", "English";
    Theme: "테마", "Theme";
    ThemeSystem: "시스템 설정", "Use system setting";
    ThemeLight: "라이트", "Light";
    ThemeDark: "다크", "Dark";
    ShowAdminNotice: "관리자 권한 안내 표시", "Show the notice about administrator rights";
    SettingsNotSaved: "설정을 저장하지 못했습니다.", "The settings could not be saved.";

    // Other messages
    PathCopied: "경로를 복사했습니다.", "Path copied.";
    CopyFailed: "경로를 복사하지 못했습니다.", "The path could not be copied.";
    ExplorerFailed: "파일 탐색기를 열지 못했습니다.", "File Explorer could not be opened.";
    TerminalFailed: "터미널을 열지 못했습니다.", "The terminal could not be opened.";
    DrivesFailed: "드라이브 목록을 가져오지 못했습니다.", "The list of drives could not be read.";
    InternalError: "내부 오류가 발생했습니다.", "An internal error occurred.";

    // Screen readers
    AccessibleRow: "{0}, 디스크 할당 크기 {1}, 상위 폴더의 {2}", "{0}, {1} on disk, {2} of its folder";
    AccessibleFolder: "폴더 {0}, 디스크 할당 크기 {1}, 상위 폴더의 {2}, 파일 {3}개", "Folder {0}, {1} on disk, {2} of its parent, {3} files";
    AccessibleExtension: "확장자 {0}, 디스크 할당 크기 {1}, {2}, 파일 {3}개", "Extension {0}, {1} on disk, {2}, {3} files";
    AccessibleTreemap: "{0}의 트리맵, 디스크 할당 크기 {1}", "Treemap of {0}, {1} on disk";
    AccessibleSplitter: "패널 크기 조절", "Resize panels";
    Computer: "내 PC", "This PC";

    // Package: hints
    HintOldWindows: "이전 Windows 설치", "Previous Windows installation";
    HintOldWindowsHelp: "업그레이드한 뒤 남겨 둔 이전 버전의 Windows입니다. 폴더를 직접 삭제하지 말고 저장소 설정의 임시 파일에서 [이전 Windows 설치]를 제거하세요. 제거하면 이전 버전으로 돌아갈 수 없습니다. 개인 파일이 남아 있지 않은지 먼저 확인하세요. 보통은 시간이 지나면 Windows가 자동으로 제거합니다.",
        "The previous version of Windows, kept after an upgrade. Do not delete the folder by hand: remove \"Previous Windows installation(s)\" under temporary files in Storage settings. You can then no longer go back to the previous version. Check first that no personal files were left in it. Windows usually removes it by itself after some time.";
    HintMemoryDump: "오류 덤프 파일", "Crash dumps";
    HintMemoryDumpHelp: "Windows나 프로그램이 비정상 종료될 때 저장된 메모리 내용입니다. 원인을 찾을 때만 필요하므로 조사 중이 아니라면 지워도 됩니다. Windows의 덤프는 저장소 설정이나 디스크 정리로 정리하세요. 개인 정보가 들어 있을 수 있으니 다른 사람에게 보낼 때 주의하세요.",
        "Memory saved when Windows or a program crashed. It is only useful for finding the cause and can be removed when nobody is investigating the crash. Use Storage settings or Disk Cleanup for the dumps of Windows. Dumps can contain private data, so be careful about passing them on.";
    HintBrowserCache: "브라우저 캐시", "Browser caches";
    HintBrowserCacheHelp: "브라우저가 저장해 둔 웹 페이지와 이미지의 사본입니다. 브라우저 설정의 인터넷 사용 기록 삭제에서 캐시된 이미지와 파일만 선택해 지우세요. 쿠키와 비밀번호는 선택하지 마세요. 브라우저를 사용하면 캐시는 다시 쌓입니다.",
        "Copies of web pages and images kept by browsers. Clear \"cached images and files\" in the settings of the browser, and leave cookies and passwords unselected. The cache fills up again as you browse.";
    HintShaderCache: "셰이더 캐시", "Shader caches";
    HintShaderCacheHelp: "그래픽 드라이버, Windows, Steam이 미리 준비해 둔 셰이더입니다. 지워도 필요할 때 다시 만들거나 내려받지만, 그동안 게임이 느리게 시작되거나 끊길 수 있습니다. 게임을 종료한 뒤 저장소 설정의 [DirectX 셰이더 캐시]나 그래픽 드라이버, Steam의 설정에서 지우세요.",
        "Shaders prepared by graphics drivers, Windows and Steam. They are built or downloaded again when needed; until then games may start slowly or stutter. Close games first, then use \"DirectX Shader Cache\" in Storage settings or the settings of the graphics driver or Steam.";
    HintPhoneBackup: "iPhone 및 iPad 백업", "iPhone and iPad backups";
    HintPhoneBackupHelp: "이 컴퓨터에 저장한 iPhone이나 iPad의 백업입니다. 기기의 유일한 백업일 수 있으니 더 새로운 백업이 있거나 더 이상 필요 없는지 꼭 확인하세요. 직접 삭제하지 말고 iTunes나 Apple 기기 앱에서 필요 없는 백업만 삭제하세요.",
        "Backups of an iPhone or iPad made on this computer. This may be the only backup of the device: check that you have a newer one or no longer need it. Delete single backups in iTunes or the Apple Devices app, not by hand.";
    HintHibernation: "최대 절전 모드 파일", "Hibernation file";
    HintHibernationHelp: "최대 절전 모드와 빠른 시작에서 메모리 내용을 저장하는 파일입니다. 직접 삭제하지 마세요. 최대 절전 모드를 사용하지 않는다면 관리자 권한으로 연 터미널에서 powercfg /h off를 실행하세요. Windows가 파일을 제거하며, 빠른 시작도 함께 꺼집니다. powercfg /h on으로 되돌릴 수 있습니다.",
        "Holds the contents of memory during hibernation and fast startup. Never delete the file by hand. If you do not use hibernation, run \"powercfg /h off\" in a terminal opened as administrator, and Windows removes the file. This also turns off fast startup. \"powercfg /h on\" turns both back on.";
    // app-types
    ViewKinds: "종류", "Kinds";
    ColumnKind: "종류", "Kind";
    KindVideos: "동영상", "Videos";
    KindPictures: "사진 및 그림", "Pictures";
    KindAudio: "음악 및 오디오", "Music and audio";
    KindDocuments: "문서", "Documents";
    KindArchives: "압축 파일", "Archives";
    KindDiskImages: "디스크 이미지 및 가상 디스크", "Disk images and virtual disks";
    KindPrograms: "프로그램 및 라이브러리", "Programs and libraries";
    KindDevelopment: "소스 코드 및 개발 파일", "Source code and developer data";
    KindData: "데이터베이스 및 로그", "Databases and logs";
    KindTemporary: "임시 파일 및 백업", "Temporary and backup files";
    KindOther: "기타", "Other";
    KindMore: "외 {0}개", "{0} more";
    AccessibleKind: "{0}, 디스크 할당 크기 {1}, {2}, 파일 {3}개", "{0}, {1} on disk, {2}, {3} files";
    // app-basket
    BasketAdded: "바구니에 담았습니다. 항목 {0}개, 디스크 할당 크기 {1}", "Added to the basket. Items: {0}, {1} on disk";
    BasketHasIt: "이미 바구니에 담긴 항목입니다.", "This is already in the basket.";
    BasketFull: "바구니에는 항목을 {0}개까지만 담을 수 있습니다.", "The basket holds at most {0} items.";
    // app-cleanup: old files and build output
    ViewHints: "힌트", "Hints";
    ViewOld: "오래된 파일", "Old files";
    ViewBuilds: "빌드 결과", "Build output";
    Searching: "찾는 중...", "Searching...";
    AgeHalfYear: "6개월 이상", "6 months or more";
    AgeYear: "1년 이상", "1 year or more";
    AgeTwoYears: "2년 이상", "2 years or more";
    OldHelp: "오랫동안 수정되지 않은 파일과 폴더입니다. 수정일은 마지막으로 사용한 날짜가 아닙니다. 설치된 프로그램의 파일은 예전 날짜를 그대로 유지하는 경우가 많으니 필요 없는지 확인한 다음 삭제하세요.",
        "Files and folders that were not modified for a long time. The modification date is not the date of last use, and installers often keep old dates. Check that you no longer need an item before deleting it.";
    NoOld: "이 기간 동안 수정되지 않은 파일이 없습니다.", "Nothing has been left unmodified for this long.";
    OldOmitted: "이 밖에 {0}개가 더 있습니다.", "{0} more not listed";
    ColumnNewest: "마지막 수정일", "Last modified";
    BuildsHelp: "프로젝트에서 다시 만들 수 있는 파일입니다. 다시 만드는 데 시간이 걸리고 네트워크 연결이 필요할 수 있습니다. 아직 사용하는 프로그램이 들어 있지 않은지 먼저 확인하세요.",
        "Files that can be made again from the project. This takes time and may need a network connection. Check first for programs in them that you still need.";
    NoBuilds: "빌드 결과가 없습니다.", "No build output was found.";
    SourceModified: "소스 마지막 수정: {0}", "source last changed {0}";
    BuildRust: "Rust 빌드 결과(target)", "Rust build output (target)";
    BuildRustAdvice: "cargo clean으로 지울 수 있으며 다음 빌드 때 다시 만들어집니다.", "\"cargo clean\" removes it, and the next build makes it again.";
    BuildNode: "Node.js 패키지(node_modules)", "Node.js packages (node_modules)";
    BuildNodeAdvice: "npm install 또는 프로젝트에서 쓰는 패키지 관리자로 다시 설치할 수 있습니다.", "\"npm install\", or the package manager that the project uses, installs them again.";
    BuildDotnet: ".NET 빌드 결과(bin, obj)", ".NET build output (bin, obj)";
    BuildDotnetAdvice: "dotnet build로 다시 만들 수 있습니다. bin 폴더에 직접 넣은 파일이 없는지 확인하세요.", "\"dotnet build\" makes it again. Check that you put no files of your own into bin.";
    BuildCMake: "CMake 빌드 폴더", "CMake build folder";
    BuildCMakeAdvice: "CMake 구성과 빌드를 다시 실행하면 만들어집니다. 직접 지정한 구성 옵션은 사라지니 적어 두세요.", "Configure and build again to make it. Options that you chose when configuring are lost, so note them first.";
    BuildGradle: "Gradle 빌드 결과", "Gradle build output";
    BuildGradleAdvice: "gradlew clean으로 지울 수 있으며 다음 빌드 때 다시 만들어집니다.", "\"gradlew clean\" removes it, and the next build makes it again.";
    BuildVenv: "Python 가상 환경", "Python virtual environment";
    BuildVenvAdvice: "가상 환경을 새로 만들고 requirements.txt로 패키지를 다시 설치하세요. 이런 목록 파일이 없으면 설치된 패키지를 먼저 적어 두세요.", "Create it again and install the packages from requirements.txt. Without such a file, note the installed packages first.";
    BuildPycache: "Python 캐시(__pycache__)", "Python cache (__pycache__)";
    BuildPycacheAdvice: "Python이 필요할 때 자동으로 다시 만듭니다.", "Python makes it again when needed.";
    // app-empty
    ViewEmpty: "빈 폴더", "Empty folders";
    EmptyHelp: "하위 폴더까지 파일이 하나도 없는 폴더입니다. 프로그램에 따라 빈 폴더가 있어야 제대로 동작하기도 하니, 어디에 쓰는 폴더인지 모르면 그대로 두세요. 삭제해도 늘어나는 공간은 거의 없습니다.",
        "Folders without a single file, also in the folders inside them. Some programs expect their empty folders, so leave a folder alone if you do not know what it is for. Deleting them frees almost no space.";
    ColumnInside: "안의 폴더", "Folders inside";
    NoEmpty: "빈 폴더가 없습니다.", "No empty folders were found.";
    EmptyPartial: "검사가 끝나지 않아 빈 폴더를 찾지 않았습니다. 아직 검사하지 않은 폴더도 비어 있는 것처럼 보이기 때문입니다. 끝까지 검사하면 여기에 표시됩니다.",
        "Empty folders are listed only after a complete scan, because folders that were not reached yet look empty too.";
    EmptyLost: "파일 시스템에서 읽지 못했거나 위치를 알 수 없는 항목이 있어 해당 드라이브의 빈 폴더는 표시하지 않습니다. 드라이브 대신 폴더를 지정해 검사해 보세요.",
        "Some records of the file system could not be read or belong to no known folder, so empty folders of that drive are not listed. Try scanning a folder instead of the drive.";
    EmptyProgramPlace: "Windows나 프로그램이 사용하는 위치라서 빈 폴더를 표시하지 않습니다.",
        "This place belongs to Windows or to programs, so its empty folders are not listed.";
    // app-search
    SearchTab: "검색", "Search";
    SearchHint: "파일 또는 폴더 이름(Ctrl+F)", "File or folder name (Ctrl+F)";
    SearchKinds: "검색할 항목", "What to search for";
    SearchAll: "파일과 폴더", "Files and folders";
    SearchFiles: "파일", "Files";
    SearchFolders: "폴더", "Folders";
    SearchHelp: "입력한 단어가 모두 들어 있는 이름을 찾으며 대소문자는 구분하지 않습니다. 공백이 들어 있는 이름은 \"큰따옴표\"로 묶으세요. *는 여러 글자, ?는 한 글자를 대신하며 이때는 이름 전체가 일치해야 합니다. \\가 들어 있는 단어는 경로에서 찾습니다.",
        "Finds names that contain all words, in upper or lower case. Put \"quotes\" around a name with spaces. * stands for any characters and ? for one; the whole name must match then. A word with \\ is looked for in the path.";
    SearchNothingTyped: "찾을 이름을 위에 입력하세요.", "Type a name above.";
    SearchNoScan: "먼저 드라이브나 폴더를 검사하세요.", "Scan a drive or folder first.";
    SearchNoMatch: "일치하는 파일이나 폴더가 없습니다.", "No file or folder matches.";
    SearchNoMatchYet: "지금까지 검사한 범위에는 일치하는 항목이 없습니다. 검사가 끝나지 않아 빠진 항목이 있을 수 있습니다.",
        "Nothing matches in what has been scanned. The scan is not complete, so matches may be missing.";
    SearchSummary: "파일 {0}개, 폴더 {1}개, 합계 {2}", "{0} files, {1} folders, total {2}";
    SearchShown: "큰 순서로 {0}개만 표시", "only the largest {0} are shown";
    SearchPartial: "검사가 끝나지 않아 빠진 항목이 있을 수 있습니다.", "The scan is not complete, so matches may be missing.";
    // app-changes
    SaveSnapshot: "스냅샷 저장", "Save snapshot";
    SnapshotSaved: "스냅샷을 저장했습니다: {0}", "Snapshot saved to {0}";
    SnapshotFailed: "스냅샷을 저장하지 못했습니다.", "The snapshot could not be saved.";
    SnapshotListFailed: "저장된 스냅샷 목록을 읽지 못했습니다.", "The list of saved snapshots could not be read.";
    SavingSnapshot: "스냅샷 저장 중...", "Saving snapshot...";
    CompareNow: "현재 상태와 비교", "Compare with now";
    Comparing: "비교하는 중...", "Comparing...";
    CompareFailed: "스냅샷과 비교하지 못했습니다.", "The comparison with the snapshot failed.";
    BackToSnapshots: "스냅샷 목록으로", "Back to snapshots";
    NoSnapshots: "저장된 스냅샷이 없습니다. 지금 스냅샷을 저장해 두면 나중에 다시 검사했을 때 무엇이 커졌는지 비교할 수 있습니다.",
        "There are no snapshots yet. Save one now, and after a later scan you can compare to see what has grown.";
    SnapshotTaken: "저장 시각", "Taken";
    SnapshotEstimated: "추정 크기", "Estimated sizes";
    SnapshotExact: "정확한 크기", "Exact sizes";
    NoChanges: "달라진 항목이 없습니다.", "Nothing has changed.";
    ChangeSummary: "{1} 이후 {0}", "{0} since {1}";
    SmallFilesRow: "1 MiB 미만 파일", "Files under 1 MiB";
    ChangeNew: "새 항목", "New";
    ChangeGone: "없어짐", "Gone";
    MixedAccuracy: "한쪽은 추정 크기이고 다른 쪽은 정확한 크기입니다. 검사 방식 때문에 차이가 날 수 있습니다.",
        "One scan has estimated sizes and the other exact ones, so differences may come from the way of scanning alone.";
    IncompleteComparison: "검사하지 못한 폴더가 있습니다. 없어지거나 새로 생긴 것으로 표시된 항목이 실제로는 그대로일 수 있습니다.",
        "A scan was incomplete. Entries shown as gone or new may not have changed.";
    RenamedHelp: "이름을 바꾸거나 옮긴 폴더는 없어진 항목과 새 항목으로 표시됩니다.",
        "A folder that was renamed or moved appears as gone and as new.";
    ColumnBefore: "이전", "Before";
    ColumnAfter: "현재", "Now";
    ColumnChange: "변화량", "Change";
    ColumnTaken: "저장 시각", "Taken";
    ColumnFileSize: "파일 크기", "File size";
    UpFolder: "상위 폴더", "Up one folder";
    // ui-basket
    BasketHelp: "모아 두었다가 한 번에 정리할 항목입니다. 자동으로 담거나 삭제하지 않습니다.", "Items you collect to clean up together. Nothing is added or deleted automatically.";
    BasketEmpty: "바구니가 비어 있습니다. 목록이나 트리맵의 항목을 마우스 오른쪽 단추로 클릭하고 [바구니에 담기]를 선택하세요.",
        "The basket is empty. Right-click an item in a list or the treemap and choose \"Add to basket\".";
    BasketSummary: "항목 {0}개, 디스크 할당 크기 {1}", "Items: {0}, size on disk: {1}";
    BasketLimits: "휴지통으로 이동한 항목은 휴지통을 비워야 여유 공간이 늘어납니다. 하드 링크로 공유된 파일은 마지막 링크까지 삭제해야 여유 공간이 늘어납니다.",
        "Items moved to the Recycle Bin free space only after you empty it. Files shared by hard links free space only when the last link is gone.";
    RemoveFromBasket: "바구니에서 빼기", "Remove";
    EmptyBasket: "바구니 비우기", "Empty basket";
    // app-details
    Details: "속성", "Details";
    DetailsKind: "종류", "Kind";
    KindFile: "파일", "File";
    KindFolder: "폴더", "Folder";
    SizeInBytes: "{0}({1}바이트)", "{0} ({1} bytes)";
    ShareOfParent: "상위 폴더 중 비율", "Share of folder";
    ShareOfScan: "검사 대상 중 비율", "Share of scan";
    FilesInside: "포함된 파일", "Files inside";
    FoldersInside: "포함된 폴더", "Folders inside";
    DetailsCreated: "만든 날짜", "Created";
    DetailsUnknown: "알 수 없음", "Unknown";
    NewestInside: "최근 수정한 파일", "Newest file";
    LargestInside: "가장 큰 파일", "Largest files";
    ExtensionsInside: "가장 큰 확장자", "Largest extensions";
    DetailsAttributes: "특성", "Attributes";
    NoAttributes: "없음", "None";
    AttributeReadOnly: "읽기 전용", "Read-only";
    AttributeHidden: "숨김", "Hidden";
    AttributeSystem: "시스템", "System";
    AttributeArchive: "보관", "Archive";
    AttributeTemporary: "임시", "Temporary";
    AttributeEncrypted: "암호화됨", "Encrypted";
    AttributePinned: "이 장치에 항상 유지", "Always kept on this device";
    AttributeUnpinned: "온라인 전용으로 전환 가능", "May become online-only";
    AttributeReparse: "재분석 지점", "Reparse point";
    AttributeNotIndexed: "색인 안 함", "Not indexed";
    NotePartial: "검사가 완료되지 않아 지금까지 찾은 내용만 포함합니다.", "The scan is not complete, so this covers only what was found.";
    NoteUnreadable: "이 폴더에는 읽지 못한 내용이 있으며 합계에 포함되지 않았습니다.", "Not everything in this folder could be read. What is missing is not included in the totals.";
    NoteLink: "다른 위치를 가리키는 링크입니다. 링크를 따라가지 않으며 대상의 크기는 여기에 포함하지 않습니다.",
        "A link to another place. It is not followed, and the size of its target is not included here.";
    NoteHardLink: "다른 곳에서 이미 계산한 파일의 또 다른 이름(하드 링크)입니다. 그래서 여기서는 크기를 0으로 표시합니다.",
        "A further name (hard link) of a file counted elsewhere, so its size here is 0.";
    NoteOnlineOnly: "온라인 전용: 내용이 이 컴퓨터에 없거나 일부만 있습니다. 파일을 열면 내려받습니다.",
        "Online-only: some or all of the content is not on this computer. Opening the file downloads it.";
    NoteSparse: "스파스: 비어 있는 부분은 디스크 공간을 차지하지 않습니다.", "Sparse: empty parts of the file take no space on disk.";
    NoteCompressed: "압축됨: Windows가 압축해서 저장하므로 디스크에서 차지하는 공간이 더 작을 수 있습니다.",
        "Compressed: Windows stores it compressed, so it may take less space on disk.";
    NoteResident: "아주 작은 파일이어서 파일 목록(MFT) 안에 저장되고 별도의 공간을 차지하지 않는 것으로 추정합니다.",
        "The file is so small that it is probably stored inside the file table (MFT) and takes no space of its own.";
    NoteReparse: "Windows 기능이나 다른 프로그램이 특별하게 처리하는 항목(재분석 지점)입니다.",
        "Handled in a special way by a Windows feature or another program (reparse point).";
    // ui-changes
    Snapshots: "스냅샷", "Snapshots";
    // ui-treemap
    ColorByAge: "수정 시기별로 색칠", "Color by age";
    ColorByExtension: "확장자별로 색칠", "Color by extension";
    ColorsShowAge: "색은 파일을 마지막으로 수정한 시기를 나타냅니다.", "Colors show how long ago files were modified.";
    ColorsShowExtension: "색은 파일 확장자를 나타냅니다.", "Colors show file extensions.";
    AgeLegend: "마지막 수정", "Last modified";
    AgeMonth: "30일 미만", "Under 30 days";
    AgeUnderHalfYear: "반년 미만", "Under half a year";
    AgeUnderYear: "1년 미만", "Under 1 year";
    AgeUnderTwoYears: "2년 미만", "Under 2 years";
    AgeOlder: "2년 이상", "2 years or more";
    AgeUnknown: "알 수 없음", "Unknown";
    FolderBlocks: "폴더 블록 보기", "Folder blocks";
    FullTreemap: "전체 보기", "All files";
    SplitBlock: "블록 쪼개기", "Split block";
    MergeBlock: "블록 합치기", "Merge block";
    MergeAllBlocks: "모두 합치기", "Merge all";
    BlockSplitHint: "클릭하면 하위로 쪼갭니다.", "Click to split this block.";
    BlockMergeHint: "이름 줄을 클릭하면 다시 합칩니다.", "Click the title bar to merge this block.";
    BlockZoomHint: "클릭하면 이 폴더로 확대합니다.", "Click to zoom into this folder.";
    TreemapBlocksHelp: "블록의 넓이는 디스크 할당 크기입니다. 폴더 블록을 클릭하면 하위로 쪼개지고, 이름 줄을 클릭하면 다시 합쳐집니다. 같은 내용을 폴더 목록에서도 볼 수 있습니다.",
        "The area of each block is its size on disk. Click a folder to split it, and its title bar to merge it again. The folder list shows the same items.";
}

/// The text in the given language. The titles of dates say so if the dates are in UTC.
pub(crate) fn t(lang: Lang, text: Text) -> &'static str {
    let text = if zone::is_known() {
        text
    } else {
        titled_utc(text)
    };
    match lang {
        Lang::Ko => text.korean(),
        Lang::En => text.english(),
    }
}

/// The title to use for a date in UTC instead of one for local time.
fn titled_utc(text: Text) -> Text {
    match text {
        Text::ColumnModified => Text::ColumnModifiedUtc,
        Text::ColumnNewest => Text::ColumnNewestUtc,
        Text::ColumnTaken => Text::ColumnTakenUtc,
        other => other,
    }
}

/// The text with each `{n}` replaced by `values[n]`. The values themselves are not
/// searched, so they may contain braces.
pub(crate) fn fill(lang: Lang, text: Text, values: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = t(lang, text);
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let value = after
            .split_once('}')
            .and_then(|(index, tail)| Some((values.get(index.parse::<usize>().ok()?)?, tail)));
        match value {
            Some((value, tail)) => {
                out.push_str(value);
                rest = tail;
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A size with one decimal place, in multiples of 1024 and labelled so (KiB, MiB, GiB).
pub(crate) fn size(bytes: u64) -> String {
    const TIB: u64 = 1 << 40;
    if bytes >= TIB {
        // Two places, because a tenth of a TiB is already more than 100 GiB.
        let hundredths = u128::from(bytes) * 100 / u128::from(TIB);
        return format!("{}.{:02} TiB", hundredths / 100, hundredths % 100);
    }
    human_bytes(bytes)
}

/// [`size`] for a difference, which may be negative.
pub(crate) fn signed_size(bytes: i64) -> String {
    let sign = if bytes < 0 { "-" } else { "" };
    format!("{sign}{}", size(bytes.unsigned_abs()))
}

/// A whole number with thousands separators, which both languages write as commas.
pub(crate) fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A share from 0 to 1 as a percentage with one decimal place.
pub(crate) fn percent(share: f64) -> String {
    format!("{:.1}%", share * 100.0)
}

/// A time in the time zone of the computer, `2025-01-31 09:30`, or an empty text if it is
/// unknown. Should the time zone be unknown, it is in UTC and the column header says so.
pub(crate) fn date(ticks: u64) -> String {
    date_in(zone::local(), ticks)
}

/// [`date`] for a sentence without a header: says itself if it is in UTC.
pub(crate) fn full_date(ticks: u64) -> String {
    let text = date(ticks);
    if text.is_empty() || zone::is_known() {
        text
    } else {
        format!("{text} UTC")
    }
}

fn date_in(zone: &TimeZone, ticks: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    // The formatter only sees numbers; its label is not true for local time.
    let text = filetime_utc(zone.to_local(ticks));
    text.strip_suffix(" UTC").unwrap_or(&text).to_string()
}

/// The marks of an entry in words, most important first.
pub(crate) fn marks(flags: NodeFlags) -> Vec<Text> {
    [
        (NodeFlags::UNREADABLE, Text::MarkUnreadable),
        (NodeFlags::LINK, Text::MarkLink),
        (NodeFlags::ONLINE_ONLY, Text::MarkOnlineOnly),
        (NodeFlags::SPARSE, Text::MarkSparse),
        (NodeFlags::COMPRESSED, Text::MarkCompressed),
    ]
    .into_iter()
    .filter(|&(flag, _)| flags.contains(flag))
    .map(|(_, text)| text)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers in `{0}`, `{1}` and so on, in ascending order.
    fn placeholders(text: &str) -> Vec<usize> {
        let mut found: Vec<usize> = text
            .split('{')
            .skip(1)
            .map(|part| {
                let (index, _) = part.split_once('}').expect("a closing brace");
                index.parse().expect("a number")
            })
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn every_text_has_both_languages_with_the_same_placeholders() {
        for &text in Text::ALL {
            let (korean, english) = (t(Lang::Ko, text), t(Lang::En, text));
            assert!(!korean.trim().is_empty(), "{text:?}");
            assert!(!english.trim().is_empty(), "{text:?}");
            let indices = placeholders(korean);
            assert_eq!(indices, placeholders(english), "{text:?}");
            // Counted from 0 without a gap, each used once.
            assert!(indices.iter().copied().eq(0..indices.len()), "{text:?}");
        }
    }

    #[test]
    fn texts_are_translated() {
        let is_hangul = |c: char| ('가'..='힣').contains(&c);
        let same = [Text::AppName, Text::LanguageKorean, Text::LanguageEnglish];
        for &text in Text::ALL {
            if same.contains(&text) {
                assert_eq!(t(Lang::Ko, text), t(Lang::En, text), "{text:?}");
                continue;
            }
            assert!(t(Lang::Ko, text).contains(is_hangul), "{text:?}");
            assert!(!t(Lang::En, text).contains(is_hangul), "{text:?}");
        }
    }

    #[test]
    fn fills_placeholders_in_any_order() {
        assert_eq!(
            fill(Lang::En, Text::DriveFree, &["1 GiB", "2 GiB"]),
            "1 GiB free of 2 GiB"
        );
        assert_eq!(
            fill(Lang::Ko, Text::DriveFree, &["1 GiB", "2 GiB"]),
            "2 GiB 중 1 GiB 사용 가능"
        );
        // Braces in file names are not placeholders, and a missing value stays visible.
        assert_eq!(
            fill(Lang::En, Text::ExportDone, &["{0}.csv"]),
            "Exported to {0}.csv"
        );
        assert_eq!(fill(Lang::En, Text::ExportDone, &[]), "Exported to {0}");
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(1023 << 30), "1023.0 GiB");
        assert_eq!(size((1 << 40) + (1 << 39)), "1.50 TiB");
        assert_eq!(size(u64::MAX), "16777215.99 TiB");
        assert_eq!(signed_size(-2048), "-2.0 KiB");
        assert_eq!(signed_size(i64::MIN), "-8388608.00 TiB");
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(count(number), text);
        }
        assert_eq!(percent(0.1234), "12.3%");
        assert_eq!(date(0), "");
        assert_eq!(date(116_444_736_000_000_000), "1970-01-01 00:00");
    }

    #[test]
    fn dates_are_in_the_time_zone() {
        let korea = TimeZone::find(|_| Some(540)).expect("a zone");
        assert_eq!(date_in(&korea, 116_444_736_000_000_000), "1970-01-01 09:00");
        assert_eq!(date_in(&korea, 0), "");
        // No test sets the zone, so here everything says UTC.
        assert_eq!(full_date(0), "");
        assert_eq!(full_date(116_444_736_000_000_000), "1970-01-01 00:00 UTC");
        assert_eq!(t(Lang::En, Text::ColumnModified), "Modified (UTC)");
        assert_eq!(Text::ColumnModified.english(), "Modified");
    }

    #[test]
    fn chooses_the_first_known_language() {
        let tags = |tags: &[&str]| -> Vec<String> { tags.iter().map(|t| t.to_string()).collect() };
        assert_eq!(Lang::choose(&tags(&["ko-KR", "en-US"])), Lang::Ko);
        assert_eq!(Lang::choose(&tags(&["ja", "KO", "en"])), Lang::Ko);
        assert_eq!(Lang::choose(&tags(&["de-DE"])), Lang::En);
        assert_eq!(Lang::choose(&[]), Lang::En);
        // Konkani is not Korean.
        assert_eq!(Lang::from_tag("kok-IN"), None);
        for lang in [Lang::Ko, Lang::En] {
            assert_eq!(Lang::from_tag(lang.tag()), Some(lang));
        }
    }

    #[test]
    fn names_the_marks() {
        let flags = NodeFlags::ONLINE_ONLY
            .union(NodeFlags::SPARSE)
            .union(NodeFlags::ESTIMATED);
        assert_eq!(marks(flags), [Text::MarkOnlineOnly, Text::MarkSparse]);
    }
}
