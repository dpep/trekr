module Naming
  def label; end
end

module Validating
  extend ActiveSupport::Concern

  included do
    extend Naming
  end

  class_methods do
    def label; end
  end
end

module Translating
  extend ActiveSupport::Concern

  included do
    extend Naming
  end

  class_methods do
    def label; end
  end
end

module Loud
  extend ActiveSupport::Concern

  included do
    extend Naming
  end

  class_methods do
    def label; end
  end
end

class Already
  extend Naming
  include Validating
end

class Twice
  include Validating
  include Translating
end

class Prepending
  prepend Loud
end

Already.label
Twice.label
Prepending.label
