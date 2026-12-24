//! Lightweight, compile-time UI translations. English is the canonical/default language.
//! Identifiers in persisted settings never depend on translated strings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    ChineseSimplified,
    ChineseTraditional,
    Vietnamese,
    Japanese,
    Korean,
}

impl Language {
    pub const ALL: [Self; 6] = [
        Self::English, Self::ChineseSimplified, Self::ChineseTraditional,
        Self::Vietnamese, Self::Japanese, Self::Korean,
    ];
    pub const NAMES: [&'static str; 6] = [
        "English", "简体中文", "繁體中文", "Tiếng Việt", "日本語", "한국어",
    ];
    pub const fn index(self) -> usize { self as usize }
    pub const fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::ChineseSimplified => "zh-CN",
            Self::ChineseTraditional => "zh-TW",
            Self::Vietnamese => "vi",
            Self::Japanese => "ja",
            Self::Korean => "ko",
        }
    }
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|lang| lang.tag().eq_ignore_ascii_case(tag))
    }
    /// Use a Windows-installed UI typeface for the script; the taskbar renderer
    /// checks glyph coverage and falls back if a custom font lacks characters.
    pub const fn preferred_font(self) -> &'static str {
        match self {
            Self::English | Self::Vietnamese => "Segoe UI",
            Self::ChineseSimplified => "Microsoft YaHei UI",
            Self::ChineseTraditional => "Microsoft JhengHei UI",
            Self::Japanese => "Yu Gothic UI",
            Self::Korean => "Malgun Gothic",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Key {
    HideWindow, ShowWindow, CompactLayout, AlwaysOnTop, TaskbarEnable,
    TaskbarTransparent, TaskbarMetrics, DownloadSpeed, UploadSpeed, CpuUsage,
    RamUsage, CpuTemperature, GpuTemperature, CityWeather, NetworkSpeedUnit,
    SearchCity, TemperatureUnit, Celsius, Fahrenheit, FontFamily, FontAuto,
    FontSelect, FontSize, Dock, AutoAdapter, Disconnected, NetworkAdapter,
    UpdateInterval, IntervalFast, IntervalBalanced, IntervalLowPower,
    ShowGraph, ShowBits, LightTheme, PauseMonitoring, Details,
    ExportHistory, OpenDataFolder, StartWithWindows, Exit, Language,
    NoActiveAdapter, InterfaceIndex, Link, PhysicalRam, ThisSession, Today,
    Unavailable, MonitoringAvailable, DetailsNote, DetailsTitle, CityDialogTitle,
    CityPrompt, CitySearchSave, Cancel, Paused, Check, Live, SelectingAdapter,
    Down, Up, Download, Upload, FooterPaused, FooterOptions, TrayHelp,
    TrayPaused, NoAdapter, TrayUnavailable, TrayNotAvailable,
    StartupError, FolderError, SettingsSaveError,
    TemperatureHelp, TemperatureHelpText,
}

pub fn tr(lang: Language, key: Key) -> &'static str {
    use Key::*;
    let translations: [&'static str; 6] = match key {
        HideWindow => ["Hide window", "隐藏窗口", "隱藏視窗", "Ẩn cửa sổ", "ウィンドウを隠す", "창 숨기기"],
        ShowWindow => ["Show window", "显示窗口", "顯示視窗", "Hiện cửa sổ", "ウィンドウを表示", "창 표시"],
        CompactLayout => ["Compact layout (double-click)", "紧凑布局（双击）", "精簡配置（按兩下）", "Giao diện thu gọn (nhấp đúp)", "コンパクト表示（ダブルクリック）", "간단 보기 (두 번 클릭)"],
        AlwaysOnTop => ["Always on top", "窗口置顶", "視窗最上層", "Luôn ở trên cùng", "常に最前面に表示", "항상 위에 표시"],
        TaskbarEnable => ["Show on Windows 11 taskbar", "在 Windows 11 任务栏上显示", "顯示於 Windows 11 工作列", "Hiển thị trên taskbar Windows 11", "Windows 11 タスクバーに表示", "Windows 11 작업 표시줄에 표시"],
        TaskbarTransparent => ["Transparent taskbar background", "透明任务栏背景", "透明工作列背景", "Nền taskbar trong suốt", "タスクバーの背景を透明にする", "작업 표시줄 배경 투명하게"],
        TaskbarMetrics => ["Taskbar: displayed metrics", "任务栏：显示的指标", "工作列：顯示項目", "Taskbar: thông số hiển thị", "タスクバー：表示項目", "작업 표시줄: 표시 항목"],
        DownloadSpeed => ["Download speed", "下载速度", "下載速度", "Tốc độ tải xuống", "ダウンロード速度", "다운로드 속도"],
        UploadSpeed => ["Upload speed", "上传速度", "上傳速度", "Tốc độ tải lên", "アップロード速度", "업로드 속도"],
        CpuUsage => ["CPU usage", "CPU 使用率", "CPU 使用率", "Mức dùng CPU", "CPU 使用率", "CPU 사용률"],
        RamUsage => ["RAM usage", "内存使用率", "記憶體使用率", "Mức dùng RAM", "メモリ使用率", "메모리 사용률"],
        CpuTemperature => ["CPU temperature", "CPU 温度", "CPU 溫度", "Nhiệt độ CPU", "CPU 温度", "CPU 온도"],
        GpuTemperature => ["GPU temperature", "GPU 温度", "GPU 溫度", "Nhiệt độ GPU", "GPU 温度", "GPU 온도"],
        CityWeather => ["City weather", "城市天气", "城市天氣", "Thời tiết thành phố", "都市の天気", "도시 날씨"],
        NetworkSpeedUnit => ["Taskbar: network speed unit", "任务栏：网速单位", "工作列：網速單位", "Taskbar: đơn vị tốc độ mạng", "タスクバー：通信速度の単位", "작업 표시줄: 네트워크 속도 단위"],
        SearchCity => ["Search city / change weather location...", "搜索城市 / 更改天气位置…", "搜尋城市／變更天氣位置…", "Tìm thành phố / đổi vị trí thời tiết...", "都市の検索／天気の場所を変更…", "도시 검색 / 날씨 위치 변경..."],
        TemperatureUnit => ["Temperature unit", "温度单位", "溫度單位", "Đơn vị nhiệt độ", "温度単位", "온도 단위"],
        Celsius => ["Celsius (°C)", "摄氏度 (°C)", "攝氏度 (°C)", "Độ C (°C)", "摂氏 (°C)", "섭씨 (°C)"],
        Fahrenheit => ["Fahrenheit (°F)", "华氏度 (°F)", "華氏度 (°F)", "Độ F (°F)", "華氏 (°F)", "화씨 (°F)"],
        FontFamily => ["Taskbar: font family", "任务栏：字体", "工作列：字型", "Taskbar: phông chữ", "タスクバー：フォント", "작업 표시줄: 글꼴"],
        FontAuto => ["Automatic (recommended for language)", "自动（根据语言推荐）", "自動（依語言推薦）", "Tự động (theo ngôn ngữ)", "自動（言語に合わせて選択）", "자동 (언어에 맞게 추천)"],
        FontSelect => ["Choose any installed font...", "选择已安装的字体…", "選擇已安裝的字型…", "Chọn font đã cài đặt...", "インストール済みのフォントを選択…", "설치된 글꼴 선택..."],
        FontSize => ["Taskbar: font size", "任务栏：字号", "工作列：字型大小", "Taskbar: cỡ chữ", "タスクバー：文字サイズ", "작업 표시줄: 글자 크기"],
        Dock => ["Dock bottom-right (work area)", "停靠右下角（工作区）", "固定於右下角（工作區）", "Ghim góc dưới phải (vùng làm việc)", "右下に配置（作業領域）", "오른쪽 아래 고정 (작업 영역)"],
        AutoAdapter => ["Auto — one active interface", "自动—选择活动网卡", "自動－選取作用中網卡", "Tự động — một card mạng đang hoạt động", "自動 — 使用中のアダプター", "자동 — 활성 어댑터 하나"],
        Disconnected => ["[disconnected]", "[已断开]", "[已中斷]", "[ngắt kết nối]", "[未接続]", "[연결 끊김]"],
        NetworkAdapter => ["Network adapter", "网络适配器", "網路介面卡", "Card mạng", "ネットワークアダプター", "네트워크 어댑터"],
        UpdateInterval => ["Update interval", "更新间隔", "更新間隔", "Chu kỳ cập nhật", "更新間隔", "업데이트 간격"],
        IntervalFast => ["250 ms — fast", "250 毫秒 — 快速", "250 毫秒 — 快速", "250 ms — nhanh", "250 ms — 高速", "250 ms — 빠름"],
        IntervalBalanced => ["1 second — balanced", "1 秒 — 均衡", "1 秒 — 均衡", "1 giây — cân bằng", "1 秒 — バランス", "1초 — 균형"],
        IntervalLowPower => ["2 seconds — low power", "2 秒 — 省电", "2 秒 — 省電", "2 giây — tiết kiệm điện", "2 秒 — 省電力", "2초 — 절전"],
        ShowGraph => ["Show recent traffic graph", "显示最近流量图", "顯示近期流量圖", "Hiện biểu đồ lưu lượng gần đây", "最近の通信量グラフを表示", "최근 트래픽 그래프 표시"],
        ShowBits => ["Show speed in bits/s", "速度以 bit/s 显示", "速度以 bit/s 顯示", "Hiện tốc độ theo bit/s", "速度を bit/s で表示", "속도를 bit/s로 표시"],
        LightTheme => ["Light theme", "浅色主题", "淺色主題", "Giao diện sáng", "ライトテーマ", "라이트 테마"],
        PauseMonitoring => ["Pause monitoring", "暂停监控", "暫停監控", "Tạm dừng giám sát", "監視を一時停止", "모니터링 일시 중지"],
        Details => ["Adapter and usage details...", "网卡和流量详情…", "網卡與流量詳細資訊…", "Chi tiết card mạng và lưu lượng...", "アダプターと使用量の詳細…", "어댑터 및 사용량 상세..."],
        ExportHistory => ["Export history CSV...", "导出历史 CSV…", "匯出歷史 CSV…", "Xuất lịch sử CSV...", "履歴を CSV に出力…", "기록 CSV 내보내기..."],
        OpenDataFolder => ["Open data folder", "打开数据文件夹", "開啟資料夾", "Mở thư mục dữ liệu", "データフォルダーを開く", "데이터 폴더 열기"],
        StartWithWindows => ["Start with Windows", "开机启动", "隨 Windows 啟動", "Khởi động cùng Windows", "Windows 起動時に実行", "Windows 시작 시 실행"],
        Exit => ["Exit", "退出", "結束", "Thoát", "終了", "종료"],
        Language => ["Display language", "显示语言", "顯示語言", "Ngôn ngữ hiển thị", "表示言語", "표시 언어"],
        NoActiveAdapter => ["No active adapter", "无活动网卡", "沒有作用中的網卡", "Không có card mạng hoạt động", "使用中のアダプターなし", "활성 어댑터 없음"],
        InterfaceIndex => ["Interface index", "接口索引", "介面索引", "Chỉ số giao diện mạng", "インターフェース番号", "인터페이스 인덱스"],
        Link => ["Link", "链路", "連線", "Liên kết", "リンク", "링크"],
        PhysicalRam => ["Physical RAM", "物理内存", "實體記憶體", "RAM vật lý", "物理メモリ", "물리 메모리"],
        ThisSession => ["This session", "本次会话", "本次工作階段", "Phiên hiện tại", "今回のセッション", "현재 세션"],
        Today => ["Today", "今日", "今天", "Hôm nay", "今日", "오늘"],
        Unavailable => ["Unavailable", "不可用", "無法使用", "Không khả dụng", "利用不可", "사용 불가"],
        MonitoringAvailable => ["Monitoring available", "监控正常", "監控正常", "Giám sát đang hoạt động", "監視可能", "모니터링 가능"],
        DetailsNote => ["Counters measure traffic through the chosen interface, including LAN. Daily totals include only samples while monitoring. The graph retains up to 120 samples.", "计数器包含所选网卡的局域网流量。每日统计仅包括监控期间的数据。图表最多保留 120 个样本。", "計數器包含所選網卡的區域網路流量。每日統計僅包含監控期間資料。圖表最多保留 120 筆樣本。", "Bộ đếm gồm cả lưu lượng LAN qua card mạng đã chọn. Tổng theo ngày chỉ tính khi ứng dụng đang giám sát. Biểu đồ giữ tối đa 120 mẫu.", "カウンターには選択したアダプターの LAN 通信も含まれます。日別集計は監視中のみ記録し、グラフは最大 120 サンプルを保持します。", "카운터에는 선택한 어댑터의 LAN 트래픽도 포함됩니다. 일별 합계는 모니터링 중에만 기록하며 그래프는 최대 120개 샘플을 유지합니다."],
        DetailsTitle => ["Traffic Monitor Rust — details", "Traffic Monitor Rust — 详情", "Traffic Monitor Rust — 詳細資訊", "Traffic Monitor Rust — Chi tiết", "Traffic Monitor Rust — 詳細", "Traffic Monitor Rust — 상세"],
        CityDialogTitle => ["Search city — Traffic Monitor Rust", "搜索城市 — Traffic Monitor Rust", "搜尋城市 — Traffic Monitor Rust", "Tìm thành phố — Traffic Monitor Rust", "都市検索 — Traffic Monitor Rust", "도시 검색 — Traffic Monitor Rust"],
        CityPrompt => ["City (e.g. Osaka, Japan):", "城市（例如 Osaka, Japan）：", "城市（例如 Osaka, Japan）：", "Thành phố (ví dụ Osaka, Japan):", "都市名（例：Osaka, Japan）：", "도시 (예: Osaka, Japan):"],
        CitySearchSave => ["Search / Save", "搜索 / 保存", "搜尋／儲存", "Tìm / Lưu", "検索／保存", "검색 / 저장"],
        Cancel => ["Cancel", "取消", "取消", "Hủy", "キャンセル", "취소"],
        Paused => ["PAUSED", "已暂停", "已暫停", "ĐÃ TẠM DỪNG", "一時停止", "일시 중지"],
        Check => ["CHECK", "请检查", "請檢查", "KIỂM TRA", "要確認", "확인 필요"],
        Live => ["LIVE", "实时", "即時", "ĐANG CHẠY", "稼働中", "실시간"],
        SelectingAdapter => ["Selecting network adapter...", "正在选择网卡…", "正在選取網卡…", "Đang chọn card mạng...", "アダプターを選択中…", "네트워크 어댑터 선택 중..."],
        Down => ["DOWN", "下载", "下載", "TẢI XUỐNG", "受信", "다운로드"],
        Up => ["UP", "上传", "上傳", "TẢI LÊN", "送信", "업로드"],
        Download => ["DOWNLOAD", "下载", "下載", "TẢI XUỐNG", "ダウンロード", "다운로드"],
        Upload => ["UPLOAD", "上传", "上傳", "TẢI LÊN", "アップロード", "업로드"],
        FooterPaused => ["Paused • right-click to resume", "已暂停 • 右键继续", "已暫停 • 按右鍵繼續", "Đã tạm dừng • nhấp phải để tiếp tục", "一時停止中 • 右クリックで再開", "일시 중지 • 우클릭하여 재개"],
        FooterOptions => ["right-click for options", "右键打开选项", "按右鍵開啟選項", "nhấp phải để mở tùy chọn", "右クリックで設定", "우클릭하여 옵션 열기"],
        TrayHelp => ["Traffic Monitor Rust — right-click for options", "Traffic Monitor Rust — 右键打开选项", "Traffic Monitor Rust — 按右鍵開啟選項", "Traffic Monitor Rust — nhấp phải để mở tùy chọn", "Traffic Monitor Rust — 右クリックで設定", "Traffic Monitor Rust — 우클릭하여 옵션 열기"],
        TrayPaused => ["Traffic Monitor Rust — paused", "Traffic Monitor Rust — 已暂停", "Traffic Monitor Rust — 已暫停", "Traffic Monitor Rust — đã tạm dừng", "Traffic Monitor Rust — 一時停止中", "Traffic Monitor Rust — 일시 중지"],
        NoAdapter => ["No adapter", "无网卡", "沒有網卡", "Không có card mạng", "アダプターなし", "어댑터 없음"],
        TrayUnavailable => ["Tray unavailable — window kept visible; try hiding again later", "托盘不可用 — 保持窗口显示，请稍后再试", "系統匣無法使用 — 視窗保持顯示，請稍後重試", "Khay hệ thống lỗi — vẫn giữ cửa sổ; hãy thử lại sau", "通知領域が使えないためウィンドウを表示したままにします", "알림 영역을 사용할 수 없어 창을 유지합니다"],
        TrayNotAvailable => ["Could not create a tray icon. The window will remain visible.", "无法创建托盘图标，窗口将保持显示。", "無法建立系統匣圖示，視窗將保持顯示。", "Không thể tạo biểu tượng khay hệ thống; cửa sổ sẽ tiếp tục hiển thị.", "通知領域のアイコンを作成できないため、ウィンドウを表示したままにします。", "알림 영역 아이콘을 만들지 못해 창을 계속 표시합니다."],
        StartupError => ["Could not update startup setting", "无法更新开机启动设置", "無法更新開機啟動設定", "Không thể cập nhật chế độ khởi động", "自動起動の設定を変更できません", "시작 프로그램 설정을 변경할 수 없습니다"],
        FolderError => ["Could not open data folder", "无法打开数据文件夹", "無法開啟資料夾", "Không thể mở thư mục dữ liệu", "データフォルダーを開けません", "데이터 폴더를 열 수 없습니다"],
        TemperatureHelp => ["CPU temperature / sensor setup...", "CPU 温度 / 传感器设置...", "CPU 溫度／感測器設定...", "Thiết lập cảm biến nhiệt CPU...", "CPU 温度・センサー設定...", "CPU 온도 센서 설정..."],
        TemperatureHelpText => [
            "CPU temperature uses only LibreHardwareMonitorLib.dll through the direct sensor bridge, as in TrafficMonitor's HardwareMonitor plugin. Core Average is preferred; otherwise the first valid temperature sensor belonging to CPU hardware. No HWiNFO, web server, or motherboard fallback. The sensor bridge and DLL files must be next to the Rust EXE. Build the bridge with build-release.bat and the path to your working TrafficMonitor folder.",
            "CPU 温度仅通过直接传感器桥接读取 LibreHardwareMonitorLib.dll，与 TrafficMonitor 插件一致。优先选择 Core Average，否则选择 CPU 设备的首个有效温度传感器。不使用 HWiNFO、Web 服务或主板备用传感器。请使用原始 TrafficMonitor 文件夹构建传感器桥接程序。",
            "CPU 溫度僅透過直接感測器橋接讀取 LibreHardwareMonitorLib.dll，與 TrafficMonitor 外掛一致。優先選擇 Core Average，否則選擇 CPU 裝置的第一個有效溫度感測器。不使用 HWiNFO、Web 服務或主機板備援來源。請利用原始 TrafficMonitor 資料夾建置感測器橋接程式。",
            "Nhiệt độ CPU chỉ lấy trực tiếp từ LibreHardwareMonitorLib.dll, giống plugin của TrafficMonitor. Ưu tiên Core Average; nếu không có, chọn cảm biến nhiệt CPU hợp lệ đầu tiên. Không dùng HWiNFO, web server hay nguồn motherboard dự phòng. Cần build sensor bridge từ thư mục TrafficMonitor đang hoạt động và đặt cạnh file EXE Rust.",
            "CPU 温度は TrafficMonitor のプラグインと同様に、直接ブリッジ経由の LibreHardwareMonitorLib.dll のみを使用します。Core Average を優先し、なければ CPU の最初の有効な温度センサーを使用します。HWiNFO、Web サーバー、マザーボードの代替値は使用しません。元の TrafficMonitor フォルダーからセンサーブリッジをビルドしてください。",
            "CPU 온도는 TrafficMonitor 플러그인과 동일하게 직접 브리지를 통해 LibreHardwareMonitorLib.dll에서만 읽습니다. Core Average를 우선하며 없으면 CPU의 첫 번째 유효 온도 센서를 선택합니다. HWiNFO, 웹 서버, 메인보드 대체값을 사용하지 않습니다. 기존 TrafficMonitor 폴더로 센서 브리지를 빌드해야 합니다.",
        ],
        SettingsSaveError => ["Could not save settings", "无法保存设置", "無法儲存設定", "Không thể lưu cài đặt", "設定を保存できません", "설정을 저장할 수 없습니다"],
    };
    translations[lang.index()]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_tags_are_stable() {
        for language in Language::ALL {
            assert_eq!(Language::from_tag(language.tag()), Some(language));
        }
        assert_eq!(Language::from_tag("xx"), None);
        assert_eq!(Language::default(), Language::English);
    }
    #[test]
    fn every_language_has_translated_main_menu() {
        for language in Language::ALL {
            assert!(!tr(language, Key::Language).trim().is_empty());
            assert!(!tr(language, Key::FontSelect).trim().is_empty());
            assert!(!tr(language, Key::CityWeather).trim().is_empty());
        }
    }
}
