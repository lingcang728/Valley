// 用户在系统里关了动画（Windows「显示动画效果」）时，卡叠直接摆到位，不翻、不摊开。
export const lessMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches
