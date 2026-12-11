// Temporary M09 A fixture only. No product dependency or test hooks.
// Built with the Windows inbox .NET Framework compiler, on the disposable runner.
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

internal static class NativeFixture {
    [ComImport, Guid("42f85136-db7e-439c-85f1-e4075d135fc8"),
     InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IFileDialog {
        [PreserveSig] int Show(IntPtr owner);
        void SetFileTypes(uint count, IntPtr specs);
        void SetFileTypeIndex(uint index);
        void GetFileTypeIndex(out uint index);
        void Advise(IntPtr events, out uint cookie);
        void Unadvise(uint cookie);
        void SetOptions(uint options);
        void GetOptions(out uint options);
        void SetDefaultFolder(IShellItem item);
        void SetFolder(IShellItem item);
        void GetFolder(out IShellItem item);
        void GetCurrentSelection(out IShellItem item);
        void SetFileName([MarshalAs(UnmanagedType.LPWStr)] string name);
        void GetFileName(out IntPtr name);
        void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
        void SetOkButtonLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
        void SetFileNameLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
        void GetResult(out IShellItem item);
    }

    [ComImport, Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe"),
     InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellItem {
        void BindToHandler(IntPtr bind, ref Guid handler, ref Guid iid, out IntPtr result);
        void GetParent(out IShellItem item);
        void GetDisplayName(uint sigdn, out IntPtr name);
    }

    private static int Picker(string kind) {
        IFileDialog dialog = (IFileDialog)Activator.CreateInstance(
            Type.GetTypeFromCLSID(new Guid("dc1c5a9c-e88a-4dde-a5a1-60f82a20aef7")));
        try {
            // Filesystem only, existing paths, no recent-items mutation.
            dialog.SetOptions(0x02000848u | (kind == "folder" ? 0x20u : 0x1000u));
            dialog.SetTitle("Process Monitor M09 picker " + kind);
            dialog.SetFileNameLabel("Fixture path:");
            dialog.SetOkButtonLabel("Select fixture");
            int hr = dialog.Show(IntPtr.Zero);
            if (hr == unchecked((int)0x800704C7)) return 2; // actual ERROR_CANCELLED
            Marshal.ThrowExceptionForHR(hr);
            IShellItem item;
            dialog.GetResult(out item);
            try {
                IntPtr name;
                item.GetDisplayName(0x80058000u, out name); // SIGDN_FILESYSPATH
                try { Console.WriteLine(Marshal.PtrToStringUni(name)); }
                finally { Marshal.FreeCoTaskMem(name); }
            } finally { Marshal.FinalReleaseComObject(item); }
            return 0;
        } finally { Marshal.FinalReleaseComObject(dialog); }
    }

    private static int Tray() {
        bool selected = false;
        using (ApplicationContext context = new ApplicationContext())
        using (NotifyIcon icon = new NotifyIcon())
        using (ContextMenu menu = new ContextMenu()) {
            menu.MenuItems.Add(new MenuItem("M09 Exit fixture", delegate {
                selected = true;
                icon.Visible = false;
                context.ExitThread();
            }));
            icon.Icon = SystemIcons.Application;
            icon.Text = "Process Monitor M09 tray probe";
            icon.ContextMenu = menu;
            icon.Visible = true;
            try { Application.Run(context); }
            finally { icon.Visible = false; }
        }
        return selected ? 19 : 3;
    }

    [STAThread]
    public static int Main(string[] args) {
        Console.OutputEncoding = new UTF8Encoding(false);
        if (args.Length != 1) return 4;
        if (args[0] == "tray") return Tray();
        if (args[0] == "file" || args[0] == "folder") return Picker(args[0]);
        return 4;
    }
}
