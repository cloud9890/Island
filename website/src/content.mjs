import {existsSync} from 'node:fs';
export const repo='https://github.com/cloud9890/Island';
export const version='1.3.16';
export const setupName='Island-'+version+'-Setup.exe';
export const zipName='Island-'+version+'-Windows-x64-Portable.zip';
export const files=[setupName,zipName,'SHA256SUMS.txt'];
export const bundled=files.every(name=>existsSync('../app/'+version+'/'+name));
const releases=repo+'/releases';
export const installer=bundled?'./downloads/'+setupName:releases;
export const questions=[
  ['Is this the same app as Island?', 'Yes. Island became Notch Island in version 1.3.16. The new icon is a blue N. The Windows executable is still called Island.exe so upgrades can use the same installation.'],
  ['What do I need to run it?', 'A Windows x64 PC with the Microsoft Edge WebView2 Runtime. You can watch the tour on your phone and use its browser for Phone Drop.'],
  ['How do I install Notch Island?', 'Select Download for Windows, run the installer and follow the prompts. If Island is already running, quit it from the system tray first.'],
  ['How do I send files to my phone?', 'Connect both devices to the same trusted Wi-Fi network. Open Shelf, connect your phone and scan the QR code. Phone Drop uses a local, self-signed certificate. If the browser shows a warning, verify the certificate fingerprint in Devices before connecting. Match the pairing code on both devices and approve the browser on your PC.'],
  ['Can I change the layout?', 'Right-click the blue N in the system tray and open Settings. Choose a notch or capsule, change its size and decide which modules appear.']
];
