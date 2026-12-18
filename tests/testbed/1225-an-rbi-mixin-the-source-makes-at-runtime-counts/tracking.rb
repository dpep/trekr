module Tracking
  extend ActiveSupport::Concern

  def track; end
end

module SafeInit
  def new
    super
  end
end
