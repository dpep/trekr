class ChipComponent < ViewComponent::Base
  def label = "chip"
end

class LoudChipComponent < ChipComponent
  def label = "CHIP"
end
