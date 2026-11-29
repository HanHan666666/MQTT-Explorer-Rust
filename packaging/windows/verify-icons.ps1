#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Installer,
    [Parameter(Mandatory)]
    [string] $Portable,
    [Parameter(Mandatory)]
    [string] $Icon
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Icon verification requires Windows.' }

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace MqttExplorerRust.Packaging
{
    public static class IconVerifier
    {
        private const uint LoadLibraryAsDataFileExclusive = 0x40;
        private const int IconResource = 3;
        private const int GroupIconResource = 14;
        private const int DirectoryHeaderSize = 6;
        private const int FileEntrySize = 16;
        private const int GroupEntrySize = 14;
        private const int ImageHeaderSize = 12;

        private sealed class ResourceModule : SafeHandleZeroOrMinusOneIsInvalid
        {
            public ResourceModule() : base(true) { }
            protected override bool ReleaseHandle() => FreeLibrary(handle);
        }

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern ResourceModule LoadLibraryExW(string path, IntPtr file, uint flags);

        [DllImport("kernel32.dll", ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool FreeLibrary(IntPtr module);

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        private static extern IntPtr FindResourceW(ResourceModule module, IntPtr name, IntPtr type);

        [DllImport("kernel32.dll", ExactSpelling = true)]
        private static extern uint SizeofResource(ResourceModule module, IntPtr resource);

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        private static extern IntPtr LoadResource(ResourceModule module, IntPtr resource);

        [DllImport("kernel32.dll", ExactSpelling = true)]
        private static extern IntPtr LockResource(IntPtr resource);

        public static void Verify(string executablePath, string iconPath, bool installer)
        {
            byte[] icon = File.ReadAllBytes(iconPath);
            if (icon.Length < DirectoryHeaderSize || BitConverter.ToUInt16(icon, 0) != 0 ||
                BitConverter.ToUInt16(icon, 2) != 1)
                throw new InvalidDataException($"Not a valid ICO file: {iconPath}");

            int count = BitConverter.ToUInt16(icon, 4);
            int directoryEnd = DirectoryHeaderSize + count * FileEntrySize;
            if (count == 0 || directoryEnd > icon.Length)
                throw new InvalidDataException($"Missing or truncated ICO directory: {iconPath}");

            var expectedFrames = new (int Entry, int Offset, int Size)[count];
            for (int index = 0; index < count; index++)
            {
                int entry = DirectoryHeaderSize + index * FileEntrySize;
                uint size = BitConverter.ToUInt32(icon, entry + 8);
                uint offset = BitConverter.ToUInt32(icon, entry + 12);
                if (size == 0 || offset < directoryEnd || (ulong)offset + size > (ulong)icon.Length)
                    throw new InvalidDataException($"Invalid frame {index + 1} in ICO file: {iconPath}");
                expectedFrames[index] = (entry, (int)offset, (int)size);
            }

            using var module = LoadLibraryExW(executablePath, IntPtr.Zero, LoadLibraryAsDataFileExclusive);
            if (module.IsInvalid)
                throw ResourceError($"Cannot open {executablePath} as a resource file");

            string groupLabel = installer ? "MAINICON" : "1";
            string label = $"{executablePath} icon group {groupLabel}";
            IntPtr groupName = installer ? Marshal.StringToHGlobalUni(groupLabel) : new IntPtr(1);
            try
            {
                byte[] group = ReadResource(module, groupName, GroupIconResource,
                    DirectoryHeaderSize + count * GroupEntrySize, label);
                if (!group.AsSpan(0, DirectoryHeaderSize).SequenceEqual(icon.AsSpan(0, DirectoryHeaderSize)))
                    throw new InvalidDataException($"{label} does not have the expected ICO frame count and type.");

                var matched = new bool[count];
                for (int index = 0; index < count; index++)
                {
                    int entry = DirectoryHeaderSize + index * GroupEntrySize;
                    uint size = BitConverter.ToUInt32(group, entry + 8);
                    ushort id = BitConverter.ToUInt16(group, entry + ImageHeaderSize);
                    if (id == 0 || size == 0 || size > icon.Length)
                        throw new InvalidDataException($"{label} has an invalid frame reference at index {index + 1}.");

                    byte[] frame = ReadResource(module, new IntPtr(id), IconResource, (int)size,
                        $"{label}, referenced frame {id}");
                    bool found = false;
                    for (int candidate = 0; candidate < count; candidate++)
                    {
                        var expected = expectedFrames[candidate];
                        if (!matched[candidate] && group.AsSpan(entry, ImageHeaderSize)
                            .SequenceEqual(icon.AsSpan(expected.Entry, ImageHeaderSize)) &&
                            frame.AsSpan().SequenceEqual(icon.AsSpan(expected.Offset, expected.Size)))
                        {
                            matched[candidate] = true;
                            found = true;
                            break;
                        }
                    }
                    if (!found)
                        throw new InvalidDataException($"{label}, referenced frame {id} does not match {iconPath}.");
                }
            }
            finally
            {
                if (installer) Marshal.FreeHGlobal(groupName);
            }
        }

        private static byte[] ReadResource(ResourceModule module, IntPtr name, int type, int size, string label)
        {
            IntPtr resource = FindResourceW(module, name, new IntPtr(type));
            if (resource == IntPtr.Zero) throw ResourceError($"Missing {label}");

            uint actualSize = SizeofResource(module, resource);
            if (actualSize != size)
                throw new InvalidDataException($"{label} has {actualSize} resource bytes; expected {size}.");

            IntPtr data = LoadResource(module, resource);
            if (data == IntPtr.Zero) throw ResourceError($"Cannot read {label}");

            IntPtr pointer = LockResource(data);
            if (pointer == IntPtr.Zero) throw new InvalidDataException($"Cannot access {label}.");

            byte[] bytes = new byte[size];
            Marshal.Copy(pointer, bytes, 0, bytes.Length);
            return bytes;
        }

        private static Win32Exception ResourceError(string message)
        {
            int error = Marshal.GetLastWin32Error();
            return new Win32Exception(error, $"{message} (Win32 error {error}).");
        }
    }
}
'@

$iconFile = Get-Item -LiteralPath $Icon
$installerFile = Get-Item -LiteralPath $Installer
$portableFile = Get-Item -LiteralPath $Portable
foreach ($file in @($iconFile, $installerFile, $portableFile)) {
    if ($file -isnot [System.IO.FileInfo]) { throw "Expected a file: $($file.FullName)" }
}

$failures = foreach ($check in @(@($installerFile, $true), @($portableFile, $false))) {
    try {
        [MqttExplorerRust.Packaging.IconVerifier]::Verify($check[0].FullName, $iconFile.FullName, $check[1])
    } catch {
        $_.Exception.GetBaseException().Message
    }
}
if ($failures) { throw ($failures -join [Environment]::NewLine) }

Write-Output 'The Windows installer and portable executable contain the exact expected icon frames.'
