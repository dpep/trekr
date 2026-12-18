module Tracking
  def tracked; end
end
module Auditing
  def audited; end
end
class Base
  def self.acts_as_tracked
    include Tracking
  end
  def self.acts_as_audited
    include Auditing
  end
end
