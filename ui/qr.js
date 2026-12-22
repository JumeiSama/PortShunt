import jsQR from 'jsqr';
import QRCode from 'qrcode';

// 像素留在本机，保持单张图片的工作量有界。第一轮优先识别原色与反色，
// 加载过大的相机图片时先缩放，避免为解码分配和原图同样大的多组像素矩阵。
window.psQr = {
  async decode(file) {
    if (!file || !['image/png','image/jpeg','image/webp'].includes(file.type) || file.size > 10 * 1024 * 1024)
      throw new Error('请选择 10 MiB 以内的 PNG、JPEG 或 WebP 图片');
    const bitmap = await createImageBitmap(file).catch(() => null);
    if (!bitmap) throw new Error('无法读取图片');
    try {
      const scale = Math.min(1, 1800 / Math.max(bitmap.width,bitmap.height));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(bitmap.width * scale));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale));
      const context = canvas.getContext('2d', {willReadFrequently:true});
      context.fillStyle = '#fff';
      context.fillRect(0,0,canvas.width,canvas.height);
      context.drawImage(bitmap,0,0,canvas.width,canvas.height);
      const pixels = context.getImageData(0,0,canvas.width,canvas.height);
      const qr = jsQR(pixels.data,pixels.width,pixels.height,{inversionAttempts:'attemptBoth'});
      if (!qr?.data) throw new Error('没有识别到二维码，请换一张清晰的图片');
      return qr.data;
    } finally { bitmap.close(); }
  },
  async draw(canvas, value) {
    try { await QRCode.toCanvas(canvas,value,{errorCorrectionLevel:'M',margin:4,width:560}); }
    catch { throw new Error('订阅链接过长，无法生成二维码'); }
  }
};
